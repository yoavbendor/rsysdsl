//! Configuration checks (P2): MAC and IP clashes in a broadcast domain and layer-2 loops
//! without loop protection, each an error unless an involved element allows it with a reason.

use std::cell::RefCell;
use std::rc::Rc;
use sysml_net::capture::{CaptureRecord, CaptureSink};
use sysml_net::check::Finding;
use sysml_net::elaborate::{elaborate_units, ElaborateOptions, Override};
use sysml_net::sim::{simulate_with_capture, CaptureRequest};
use sysml_net::spec::NetSpec;

/// The reference network; `trunk2` adds a second cable between the switches (a loop).
fn spec_with(trunk2: Option<&str>, sets: &[&str]) -> NetSpec {
    let mut text = sysml_net::NET_SENSORS_REF_SYSML.to_string();
    if let Some(body) = trunk2 {
        text = text.replace(
            "        // streams (",
            &format!(
                "        interface trunk2 : EthLink connect sw1.p7 to sw2.p7 {{ {body} }}\n        // streams ("
            ),
        );
    }
    let units = vec![
        (
            "SysmlStdNet.sysml".to_string(),
            sysml_net::STD_NET_SYSML.to_string(),
        ),
        ("NetSensorsRef.sysml".to_string(), text),
    ];
    let opts = ElaborateOptions {
        root: None,
        overrides: [
            "sim.duration=0.3",
            "sim.warmup=0.1",
            "sim.traceLevel=summary",
        ]
        .iter()
        .chain(sets)
        .map(|s| s.parse::<Override>().unwrap())
        .collect(),
    };
    elaborate_units(&units, &opts).unwrap()
}

fn spec(sets: &[&str]) -> NetSpec {
    spec_with(None, sets)
}

fn only<'a>(s: &'a NetSpec, check: &str) -> Vec<&'a Finding> {
    s.findings.iter().filter(|f| f.check == check).collect()
}

const SAME_MAC: [&str; 2] = [
    r#"c1.eth.macAddress="02:00:5e:00:00:01""#,
    r#"c2.eth.macAddress="02:00:5e:00:00:01""#,
];

#[test]
fn the_reference_network_has_no_findings() {
    let s = spec(&[]);
    assert_eq!(s.findings, vec![]);
    // Derived addressing, VLAN 1 everywhere.
    assert!(s
        .nodes
        .iter()
        .all(|n| n.ports.iter().all(|p| p.vlans == [1] && p.mac.is_none())));
}

#[test]
fn a_mac_on_two_ports_of_one_domain_is_an_error() {
    let s = spec(&SAME_MAC);
    let f = only(&s, "mac_clash");
    assert_eq!(f.len(), 1, "{:?}", s.findings);
    assert!(f[0].is_error());
    assert_eq!(f[0].elements, ["baseline8.c1.eth", "baseline8.c2.eth"]);
    assert!(
        f[0].message.contains("02:00:5e:00:00:01"),
        "{}",
        f[0].message
    );
}

#[test]
fn a_mac_in_two_vlans_does_not_clash() {
    // c2 and its switch port move to VLAN 10: c1 and c2 share no broadcast domain.
    let s = spec(&[
        SAME_MAC[0],
        SAME_MAC[1],
        "c2.eth.vlans=(10)",
        "sw2.p3.vlans=(10)",
    ]);
    assert_eq!(only(&s, "mac_clash"), Vec::<&Finding>::new());
}

#[test]
fn an_allow_with_a_reason_keeps_the_finding_as_allowed() {
    let s = spec(&[
        SAME_MAC[0],
        SAME_MAC[1],
        r#"c2.eth.allow=("mac_clash: duplicate-MAC fault test")"#,
    ]);
    let f = only(&s, "mac_clash");
    assert_eq!(f.len(), 1);
    assert!(!f[0].is_error());
    assert_eq!(f[0].allowed.as_deref(), Some("duplicate-MAC fault test"));
}

#[test]
fn an_allow_without_a_reason_or_for_an_unknown_check_is_ignored() {
    let s = spec(&[
        SAME_MAC[0],
        SAME_MAC[1],
        r#"c2.eth.allow=("mac_clash", "mac_clsh: typo")"#,
    ]);
    assert!(only(&s, "mac_clash")[0].is_error());
    assert!(
        s.warnings.iter().any(|w| w.contains("without a reason")),
        "{:?}",
        s.warnings
    );
    assert!(
        s.warnings
            .iter()
            .any(|w| w.contains("`mac_clsh` is not a configuration check")),
        "{:?}",
        s.warnings
    );
}

#[test]
fn ip_clashes_are_found_against_modelled_and_derived_addresses() {
    let s = spec(&[
        r#"c1.eth.ipAddress="192.168.1.10""#,
        r#"c2.eth.ipAddress="192.168.1.10""#,
    ]);
    let f = only(&s, "ip_clash");
    assert_eq!(f.len(), 1, "{:?}", s.findings);
    assert_eq!(f[0].elements, ["baseline8.c1.eth", "baseline8.c2.eth"]);
    // a1 keeps its derived 10.0.0.1 (node 0); c1 takes it explicitly.
    let s = spec(&[r#"c1.eth.ipAddress="10.0.0.1""#]);
    let f = only(&s, "ip_clash");
    assert_eq!(f.len(), 1, "{:?}", s.findings);
    assert_eq!(f[0].elements, ["baseline8.a1.eth", "baseline8.c1.eth"]);
    assert_eq!(only(&s, "mac_clash").len(), 0);
}

#[test]
fn an_unprotected_loop_is_an_error_until_every_bridge_on_it_is_protected() {
    let s = spec_with(Some(""), &[]);
    let f = only(&s, "l2_loop");
    assert_eq!(f.len(), 1, "{:?}", s.findings);
    assert!(f[0].is_error());
    assert!(f[0].elements.contains(&"baseline8.trunk2".to_string()));
    assert!(f[0].elements.contains(&"baseline8.trunk".to_string()));
    assert!(f[0].message.contains("sw1, sw2"), "{}", f[0].message);
    // One protected bridge is not enough; both are.
    let s = spec_with(Some(""), &["sw1.loopProtection=LoopProtection::rstp"]);
    assert_eq!(only(&s, "l2_loop").len(), 1);
    let s = spec_with(Some(""), &["sw*.loopProtection=LoopProtection::rstp"]);
    assert_eq!(only(&s, "l2_loop").len(), 0, "{:?}", s.findings);
}

#[test]
fn a_loop_is_allowed_on_a_link_and_split_by_vlans() {
    let s = spec_with(
        Some(r#"attribute :>> allow = ("l2_loop: broadcast storm test");"#),
        &[],
    );
    let f = only(&s, "l2_loop");
    assert_eq!(f[0].allowed.as_deref(), Some("broadcast storm test"));
    let s = spec_with(
        Some(""),
        &[r#"trunk2.allow=("l2_loop: from the command line")"#],
    );
    assert_eq!(
        only(&s, "l2_loop")[0].allowed.as_deref(),
        Some("from the command line")
    );
    // The second trunk carries only VLAN 20: no VLAN has a cycle.
    let s = spec_with(Some(""), &["sw*.p7.vlans=(20)"]);
    assert_eq!(only(&s, "l2_loop").len(), 0, "{:?}", s.findings);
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
fn modelled_addresses_and_vlans_are_what_the_frames_carry() {
    let s = spec(&[
        r#"c1.eth.macAddress="02:00:5e:00:00:01""#,
        r#"c1.eth.ipAddress="192.168.1.10""#,
        r#"ecu2.eth.ipAddress="192.168.1.20""#,
        // c1 moves to VLAN 10; the switch ports on its path to ecu2 carry 1 and 10.
        "c1.eth.vlans=(10)",
        "sw1.p3.vlans=(10)",
        "sw*.p8.vlans=(1, 10)",
        "sw2.p5.vlans=(1, 10)",
        "ecu2.eth.vlans=(1, 10)",
    ]);
    assert_eq!(s.findings, vec![]);
    let sink = Collect::default();
    let req = CaptureRequest {
        ports: vec!["*.c1.eth".into()],
        sink: Box::new(sink.clone()),
    };
    simulate_with_capture(s, None, Some(req)).unwrap();
    let recs = sink.0.borrow();
    let data: Vec<&[u8]> = recs
        .iter()
        .map(|r| r.packet.bytes())
        .filter(|b| b[12..14] == [0x81, 0x00])
        .collect();
    assert!(!data.is_empty());
    for b in data {
        assert_eq!(b[6..12], [2, 0, 0x5e, 0, 0, 1]);
        assert_eq!(u16::from_be_bytes([b[14], b[15]]) & 0x0fff, 10);
        // IPv4 source and destination (after the 18-byte tagged Ethernet header).
        assert_eq!(b[18 + 12..18 + 16], [192, 168, 1, 10]);
        assert_eq!(b[18 + 16..18 + 20], [192, 168, 1, 20]);
    }
}

/// A fault variant as a model: the reference system plus its own members and redefinitions.
fn variant(text: &str, root: &str) -> NetSpec {
    let units = vec![
        (
            "SysmlStdNet.sysml".to_string(),
            sysml_net::STD_NET_SYSML.to_string(),
        ),
        (
            "NetSensorsRef.sysml".to_string(),
            sysml_net::NET_SENSORS_REF_SYSML.to_string(),
        ),
        ("Variant.sysml".to_string(), text.to_string()),
    ];
    let opts = ElaborateOptions {
        root: Some(root.into()),
        overrides: Vec::new(),
    };
    elaborate_units(&units, &opts).unwrap()
}

#[test]
fn a_fault_variant_is_the_base_system_with_its_changes() {
    let s = variant(
        r#"package M { private import NetSensorsRef::*; private import SysmlStdNet::*;
            part macfault :> baseline8 {
                part :>> c1 { port :>> eth { attribute :>> macAddress = "02:00:5e:00:00:01"; } }
                part :>> c2 { port :>> eth {
                    attribute :>> macAddress = "02:00:5e:00:00:01";
                    attribute :>> allow = ("mac_clash: duplicate MAC study");
                } }
            } }"#,
        "macfault",
    );
    let base = spec(&[]);
    assert_eq!(s.system, "macfault");
    // Everything of the base is there: nodes, links, streams.
    assert_eq!(s.nodes.len(), base.nodes.len());
    assert_eq!(s.links.len(), base.links.len());
    assert_eq!(s.streams.len(), base.streams.len());
    let c1 = s.nodes.iter().find(|n| n.name == "c1").unwrap();
    assert_eq!(c1.ports[0].mac, Some([2, 0, 0x5e, 0, 0, 1]));
    assert_eq!(c1.type_name, "SensorC32M30");
    let f = only(&s, "mac_clash");
    assert_eq!(f.len(), 1, "{:?}", s.findings);
    assert_eq!(f[0].allowed.as_deref(), Some("duplicate MAC study"));

    let s = variant(
        r#"package S { private import NetSensorsRef::*; private import SysmlStdNet::*;
            part storm :> baseline8 { interface trunk2 : EthLink connect sw1.p7 to sw2.p7; } }"#,
        "storm",
    );
    assert_eq!(s.links.len(), base.links.len() + 1);
    assert!(only(&s, "l2_loop")[0].is_error());
}
