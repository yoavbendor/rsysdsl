//! P1 acceptance: every generated point lifts with 0 unsupported, round-trips losslessly,
//! elaborates to the requested shape, and (sampled) validates against the OMG stdlib with
//! 0 errors and 0 warnings. Baseline8 from the builder is equivalent to NetSensorsRef.

use sysml_net::builder::{build, network, BuilderParams, IpMode, Phases, Topology};
use sysml_net::elaborate::{elaborate_units, ElaborateOptions};
use sysml_net::net::{us, BridgeKind, SimulationConfig, TraceLevel, TxPattern};
use sysml_net::spec::{NetSpec, NodeKind};

fn units(text: &str) -> Vec<(String, String)> {
    vec![
        ("SysmlStdNet.sysml".into(), sysml_net::STD_NET_SYSML.into()),
        ("gen.sysml".into(), text.into()),
    ]
}

fn check_point(p: &BuilderParams, validate: bool) -> NetSpec {
    let text = build(p).unwrap();
    let u = units(&text);
    let lifted = sysml_lift::lift_sysml_units(&u);
    assert!(
        lifted.parse_errors.is_empty(),
        "{:?}\n{text}",
        lifted.parse_errors
    );
    assert!(lifted.unsupported.is_empty(), "{:#?}", lifted.unsupported);
    let re = sysml_emit::emit_model(&lifted.model);
    let diff = sysml_lift::compare_sysml_roundtrip(&u, &[("re.sysml".into(), re)]);
    assert!(diff.fidelity_ok && diff.lossless, "{p:?}: {diff:#?}");
    if validate {
        let lib = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../third_party/omg/sysml.library");
        let v = sysml_analyze::validate_sysml_units_with_lib(&u, Some(&lib));
        assert!(v.valid && v.warning_count == 0, "{p:?}: {v:#?}\n{text}");
    }
    let spec = elaborate_units(&u, &ElaborateOptions::default()).unwrap();
    assert!(
        spec.code_defaults.is_empty(),
        "{p:?}: {:?}",
        spec.code_defaults
    );
    // The text says what the model says.
    assert_eq!(network(p).unwrap().to_spec().unwrap(), spec, "{p:?}");
    let count = |k: NodeKind| spec.nodes.iter().filter(|n| n.kind == k).count() as u32;
    assert_eq!(count(NodeKind::Sensor), p.sensors);
    assert_eq!(count(NodeKind::Bridge), p.switches);
    assert_eq!(count(NodeKind::Ecu), p.ecus);
    assert_eq!(spec.streams.len() as u32, p.sensors + 1);
    for s in &spec.streams {
        assert!(
            !s.allocated_links.is_empty(),
            "{} has no allocation",
            s.name
        );
    }
    assert!(spec.gptp.grandmaster.is_some());
    let unexpected: Vec<_> = spec
        .warnings
        .iter()
        .filter(|w| !w.contains("control loops"))
        .collect();
    assert!(unexpected.is_empty(), "{unexpected:?}");
    spec
}

#[test]
fn every_target_space_point_elaborates_and_roundtrips() {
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
                check_point(&p, false);
            }
        }
    }
}

#[test]
fn sampled_points_validate_cleanly_against_the_omg_stdlib() {
    let pts = [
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
    for p in &pts {
        check_point(p, true);
    }
}

/// Builder Baseline8 == the checked-in NetSensorsRef, compared on the elaborated network.
#[test]
fn builder_baseline8_is_equivalent_to_net_sensors_ref() {
    let p = BuilderParams {
        system: "baseline8".into(),
        sim: SimulationConfig {
            trace_level: TraceLevel::Full,
            trace_sample_interval_s: us(100.0),
            ..BuilderParams::default().sim
        },
        ..Default::default()
    };
    let gen = check_point(&p, false);
    let reference =
        elaborate_units(&sysml_net::reference_units(), &ElaborateOptions::default()).unwrap();
    let nodes = |s: &NetSpec| {
        let mut v: Vec<_> = s
            .nodes
            .iter()
            .map(|n| {
                (
                    n.name.clone(),
                    n.kind,
                    serde_json::to_string(&n.clock).unwrap(),
                    n.ports.iter().map(|p| p.link_speed_bps.0 as u64).max(),
                    serde_json::to_string(&n.bridge).unwrap(),
                    n.avg_data_rate_bps.map(|x| x.0 as u64),
                )
            })
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    };
    assert_eq!(nodes(&gen), nodes(&reference));
    let links = |s: &NetSpec| {
        let mut v: Vec<_> = s
            .links
            .iter()
            .map(|l| {
                let (a, b) = (&s.nodes[l.a.0].name, &s.nodes[l.b.0].name);
                let (a, b) = if a < b { (a, b) } else { (b, a) };
                (
                    a.clone(),
                    b.clone(),
                    (l.propagation_delay_s.0 * 1e12) as u64,
                    l.speed_bps.0 as u64,
                )
            })
            .collect();
        v.sort();
        v
    };
    assert_eq!(links(&gen), links(&reference));
    let streams = |s: &NetSpec| {
        let mut v: Vec<_> = s
            .streams
            .iter()
            .map(|x| {
                (
                    x.name.clone(),
                    s.nodes[x.talker].name.clone(),
                    s.nodes[x.listener].name.clone(),
                    x.criticality.clone(),
                    x.deadline_s,
                    serde_json::to_string(&x.traffic).unwrap(),
                )
            })
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    };
    assert_eq!(streams(&gen), streams(&reference));
    assert_eq!(gen.gptp, reference.gptp);
    assert_eq!(gen.sim, reference.sim);
    let reqs = |s: &NetSpec| {
        s.requirements
            .iter()
            .map(|r| match r {
                sysml_net::spec::RequirementSpec::StreamDeadline {
                    id,
                    max_loss_ratio,
                    streams,
                    ..
                } => {
                    let mut n: Vec<_> =
                        streams.iter().map(|i| s.streams[*i].name.clone()).collect();
                    n.sort();
                    format!("{id} {max_loss_ratio} {n:?}")
                }
                other => format!("{other:?}"),
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(reqs(&gen), reqs(&reference));
}
