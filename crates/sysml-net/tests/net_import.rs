//! `Network::from_spec` is the inverse of `Network::to_spec`: the imported model lowers back to
//! the same spec, element by element, for the reference and for every generated network.

use std::fmt::Debug;

use sysml_net::builder::{build, BuilderParams, IpMode, Phases, Topology};
use sysml_net::elaborate::{elaborate_units, ElaborateOptions};
use sysml_net::net::import::{ImportedDevice, ImportedPart};
use sysml_net::net::*;
use sysml_net::sim::NetSim;
use sysml_net::spec::{NetSpec, TraceLevel};

/// Element by element, so a mismatch names the element.
fn same_elements<T: PartialEq + Debug>(what: &str, a: &[T], b: &[T]) {
    assert_eq!(a.len(), b.len(), "{what}: count");
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        assert_eq!(x, y, "{what}[{i}]");
    }
}

/// `spec` -> model -> spec, compared part by part, then as a whole. The warnings are compared
/// on their own: the lowering writes them, so the imported spec must report the same ones.
fn assert_round_trip(what: &str, spec: &mut NetSpec) {
    spec.warnings.retain(|w| !w.starts_with("lift:"));
    let net = Network::from_spec(spec).unwrap_or_else(|e| panic!("{what}: from_spec: {e}"));
    let mut back = net
        .to_spec()
        .unwrap_or_else(|e| panic!("{what}: to_spec: {e}"));

    same_elements(&format!("{what} nodes"), &spec.nodes, &back.nodes);
    same_elements(&format!("{what} links"), &spec.links, &back.links);
    same_elements(&format!("{what} streams"), &spec.streams, &back.streams);
    assert_eq!(spec.gptp, back.gptp, "{what}: gptp");
    assert_eq!(spec.sim, back.sim, "{what}: sim");
    assert_eq!(spec.requirements, back.requirements, "{what}: requirements");
    assert_eq!(spec.findings, back.findings, "{what}: findings");
    assert_eq!(
        spec.code_defaults, back.code_defaults,
        "{what}: code_defaults"
    );
    assert_eq!(spec.warnings, back.warnings, "{what}: warnings");

    back.warnings.clear();
    spec.warnings.clear();
    assert_eq!(*spec, back, "{what}: whole spec");
}

fn units(text: &str) -> Vec<(String, String)> {
    vec![
        ("SysmlStdNet.sysml".into(), sysml_net::STD_NET_SYSML.into()),
        ("gen.sysml".into(), text.into()),
    ]
}

fn elaborate_point(p: &BuilderParams) -> NetSpec {
    let text = build(p).unwrap();
    elaborate_units(&units(&text), &ElaborateOptions::default())
        .unwrap_or_else(|e| panic!("{p:?}: elaborate: {e:?}"))
}

#[test]
fn the_reference_round_trips() {
    let mut reference =
        elaborate_units(&sysml_net::reference_units(), &ElaborateOptions::default())
            .expect("elaborate the SysML reference");
    assert_eq!(
        (
            reference.nodes.len(),
            reference.links.len(),
            reference.streams.len(),
            reference.requirements.len()
        ),
        (13, 12, 9, 2)
    );
    assert_round_trip("reference", &mut reference);
}

#[test]
fn every_builder_point_round_trips() {
    for sensors in [8, 16, 24, 32] {
        for switches in [1, 2, 4, 6] {
            for ecus in [1, 2, 4] {
                let topology = match switches % 3 {
                    0 => Topology::Star,
                    1 => Topology::Line,
                    _ => Topology::Tree,
                };
                let p = BuilderParams {
                    sensors,
                    switches,
                    ecus,
                    topology,
                    ..Default::default()
                };
                assert_round_trip(&format!("{p:?}"), &mut elaborate_point(&p));
            }
        }
    }
    let varied = [
        BuilderParams::default(),
        BuilderParams {
            sensors: 32,
            switches: 6,
            ecus: 4,
            topology: Topology::Ring,
            ip: IpMode::V6,
            phases: Phases::Random,
            pattern: TxPattern::Paced,
            bridge_kind: BridgeKind::Transparent,
            ..Default::default()
        },
        BuilderParams {
            sensors: 16,
            mix: [0, 0, 1, 1],
            switches: 4,
            ecus: 1,
            topology: Topology::Star,
            ip: IpMode::V4,
            phases: Phases::Staggered,
            ..Default::default()
        },
    ];
    for p in &varied {
        assert_round_trip(&format!("{p:?}"), &mut elaborate_point(p));
    }
}

#[test]
fn an_imported_model_simulates_like_its_spec() {
    let mut sysml = elaborate_units(&sysml_net::reference_units(), &ElaborateOptions::default())
        .expect("elaborate the SysML reference");
    sysml.warnings.retain(|w| !w.starts_with("lift:"));
    let mut imported = Network::from_spec(&sysml).unwrap().to_spec().unwrap();
    for spec in [&mut sysml, &mut imported] {
        spec.sim.duration_s = Seconds(2.3);
        spec.sim.warmup_s = Seconds(2.0);
        spec.sim.trace_level = TraceLevel::Summary;
    }
    let a = NetSim::new(sysml).unwrap().run();
    let b = NetSim::new(imported).unwrap().run();
    assert!(!a.streams.is_empty());
    assert_eq!(
        serde_json::to_value(&a).unwrap(),
        serde_json::to_value(&b).unwrap(),
        "run summaries differ"
    );
}

#[test]
fn imported_parts_are_editable_models() {
    let mut reference =
        elaborate_units(&sysml_net::reference_units(), &ElaborateOptions::default())
            .expect("elaborate the SysML reference");
    reference.warnings.retain(|w| !w.starts_with("lift:"));
    let mut net = Network::from_spec(&reference).unwrap();

    net.links
        .iter_mut()
        .find(|l| l.name == "trunk")
        .expect("the trunk cable")
        .bit_error_rate = 1e-6;
    let d1 = net
        .part_mut::<ImportedPart>("d1")
        .expect("d1 is an imported part");
    assert_eq!(d1.type_name, "SensorD128M30");
    match &mut d1.device {
        ImportedDevice::Sensor(s) => s.frame_rate_hz = Some(Hertz(25.0)),
        other => panic!("d1 is not a sensor: {other:?}"),
    }

    let mut changed = net.to_spec().unwrap();
    let d1_ix = changed.node_index("d1").unwrap();
    assert_eq!(changed.nodes[d1_ix].frame_rate_hz, Some(Hertz(25.0)));
    let trunk_ix = changed
        .links
        .iter()
        .position(|l| l.name == "trunk")
        .unwrap();
    assert_eq!(changed.links[trunk_ix].bit_error_rate, 1e-6);

    // Exactly those two values differ from the reference: put them back and the spec is equal.
    changed.nodes[d1_ix].frame_rate_hz = Some(Hertz(30.0));
    changed.links[trunk_ix].bit_error_rate = 0.0;
    changed.warnings.clear();
    reference.warnings.clear();
    assert_eq!(changed, reference, "only the two edited values may differ");
}

/// Values added to the model after the import was written still round-trip: TCAM rules, a
/// parser depth, an exact clock drift, a NIC shaper and a noisy trunk.
#[test]
fn recent_model_values_round_trip() {
    use sysml_net::net::reference::{baseline8, SensorD128M30, Tsn8PortBridge};
    let mut net = baseline8();
    {
        let sw1 = net.part_mut::<Tsn8PortBridge>("sw1").unwrap();
        sw1.bridge.parser_depth_b = 64;
        sw1.bridge.tcam.push(TcamRule {
            name: "deny".into(),
            ingress_ports: Vec::new(),
            match_envelope: false,
            normalize_untagged: false,
            counter: None,
            ingress_vlan: None,
            offset: 40,
            value: vec![0x13, 0x8a],
            mask: vec![0xff, 0xff],
            action: TcamAction::SetPcp(2),
            ..sysml_net::net::TcamRule::default()
        });
    }
    {
        let d1 = net.part_mut::<SensorD128M30>("d1").unwrap();
        d1.sensor.station.clock.drift_ppm = Some(-3.5);
        d1.sensor.station.nic.shaping_rate_bps = Some(mbps(300.0));
    }
    net.links
        .iter_mut()
        .find(|l| l.name == "trunk")
        .unwrap()
        .bit_error_rate = 1e-9;
    let spec = net.to_spec().unwrap();
    let back = Network::from_spec(&spec).unwrap().to_spec().unwrap();
    assert_eq!(back, spec);
}

/// `net-sim` and `net-check` run every network through the model: the reference and every
/// builder point take the model route; a spec the model cannot hold runs as it is, with why.
#[test]
fn runs_go_through_the_model() {
    use sysml_net::net::import::{through_model, Route};
    let reference =
        elaborate_units(&sysml_net::reference_units(), &ElaborateOptions::default()).unwrap();
    let (spec, route) = through_model(reference.clone());
    assert_eq!(route, Route::Model);
    assert_eq!(spec, reference, "warnings, lift notes included, are kept");

    let mut odd = reference.clone();
    odd.nodes[0].ports[0].queue_capacity_b[3] = Some(Bytes(1234.0));
    let (spec, route) = through_model(odd.clone());
    assert!(matches!(route, Route::SpecOnly(_)), "{route:?}");
    assert_eq!(spec, odd);
}

/// Model values the simulator does not use yet still travel: SysML (with `--set` overrides) and
/// the Rust model give the same spec and the same "not simulated yet" warnings, and the import
/// keeps them.
#[test]
fn unsimulated_model_values_travel_both_ways() {
    use sysml_net::elaborate::Override;
    use sysml_net::net::reference::{baseline8, EcuPart, SensorD128M30};
    let sets = [
        "d1.nic.interruptCoalescing=0.00005",
        "d1.nic.hwTimestamping=false",
        "d1.nic.txQueues=4",
        "d1.packetization.dscp=46",
        "ecu2.cores=2",
    ];
    let opts = ElaborateOptions {
        root: None,
        overrides: sets
            .iter()
            .map(|s| s.parse::<Override>().unwrap())
            .collect(),
    };
    let mut sysml = elaborate_units(&sysml_net::reference_units(), &opts).unwrap();
    sysml.warnings.retain(|w| !w.starts_with("lift:"));

    let mut net = baseline8();
    {
        let d1 = &mut net.part_mut::<SensorD128M30>("d1").unwrap().sensor;
        d1.station.nic.interrupt_coalescing_s = us(50.0);
        d1.station.nic.hw_timestamping = false;
        d1.station.nic.tx_queues = 4;
        d1.packetization.dscp = 46;
    }
    net.part_mut::<EcuPart>("ecu2").unwrap().ecu.cores = Some(2);
    let rust = net.to_spec().unwrap();

    let d1 = rust.nodes.iter().find(|n| n.name == "d1").unwrap();
    assert_eq!(d1.nic.unwrap().tx_queues, 4);
    let sd1 = rust.streams.iter().find(|s| s.name == "sd1").unwrap();
    assert_eq!(sd1.traffic.dscp, 46);
    for w in [
        "d1.nic.interruptCoalescing = 0.00005 s",
        "d1.nic.hwTimestamping = false",
    ] {
        assert!(
            rust.warnings.iter().any(|x| x.contains(w)),
            "{w}: {:#?}",
            rust.warnings
        );
    }
    same_elements("nodes", &sysml.nodes, &rust.nodes);
    same_elements("streams", &sysml.streams, &rust.streams);
    assert_eq!(sysml.warnings, rust.warnings);
    assert_eq!(sysml.control_loops, rust.control_loops);
    assert_eq!(sysml, rust);

    let back = Network::from_spec(&rust).unwrap().to_spec().unwrap();
    assert_eq!(back, rust);
}
