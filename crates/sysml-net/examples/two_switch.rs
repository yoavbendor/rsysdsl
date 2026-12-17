//! A vendor-independent, Rust-authored Ethernet showcase.
use sysml_ir::{
    AttributeUsage, ConnectionKind, ConnectionUsage, FlowUsage, Import, Model, Package,
    PackageMember, PartUsage, PortUsage,
};
use sysml_net::elaborate::{elaborate, ElaborateOptions};
use sysml_net::model::ByteCapacity;

#[derive(Clone, Copy)]
enum Port {
    Source,
    LeftAccess,
    LeftTrunk,
    RightTrunk,
    RightAccess,
    Sink,
}

impl Port {
    fn path(self) -> &'static str {
        match self {
            Self::Source => "source.eth",
            Self::LeftAccess => "left.p1",
            Self::LeftTrunk => "left.p2",
            Self::RightTrunk => "right.p2",
            Self::RightAccess => "right.p1",
            Self::Sink => "sink.eth",
        }
    }
}

fn part(name: &str, kind: &str) -> PartUsage {
    PartUsage {
        name: Some(name.into()),
        type_names: vec![kind.into()],
        ..Default::default()
    }
}

fn setting(name: &str, value: impl ToString, unit: Option<&str>) -> AttributeUsage {
    AttributeUsage {
        redefines: vec![name.into()],
        value: Some(value.to_string()),
        unit: unit.map(str::to_owned),
        is_keywordless: true,
        ..Default::default()
    }
}

fn bridge(name: &str, buffer: ByteCapacity) -> PartUsage {
    let mut bridge = part(name, "Bridge");
    bridge.ports = ["p1", "p2"]
        .into_iter()
        .map(|name| PortUsage {
            name: name.into(),
            subsets: vec!["ports".into()],
            ..Default::default()
        })
        .collect();
    // Uses the library's strict-priority queues and identity PCP mapping.
    bridge.attributes = vec![setting("sharedBuffer", buffer.bytes(), Some("B"))];
    bridge
}

fn link(name: &str, from: Port, to: Port) -> ConnectionUsage {
    ConnectionUsage {
        kind: ConnectionKind::Interface,
        name: Some(name.into()),
        type_name: Some("EthLink".into()),
        from: Some(from.path().into()),
        to: Some(to.path().into()),
        ..Default::default()
    }
}

fn model() -> Model {
    let buffer = ByteCapacity::new(8192).expect("valid showcase buffer");
    let mut ptp = part("timing", "GptpDomain");
    ptp.nested_parts.push(PartUsage {
        is_ref: true,
        is_bare_ref: true,
        redefines: vec!["grandmaster".into()],
        default_value: Some("sink.clock".into()),
        value_is_bound: true,
        ..Default::default()
    });
    let mut sim = part("sim", "SimulationConfig");
    sim.attributes = vec![
        setting("duration", "0.5", Some("s")),
        setting("warmup", "0.0", Some("s")),
    ];
    let system = PartUsage {
        name: Some("demo".into()),
        nested_parts: vec![
            part("source", "EndStation"),
            bridge("left", buffer),
            bridge("right", buffer),
            part("sink", "EndStation"),
            ptp,
            sim,
        ],
        connections: vec![
            link("sourceLink", Port::Source, Port::LeftAccess),
            link("trunkLink", Port::LeftTrunk, Port::RightTrunk),
            link("sinkLink", Port::RightAccess, Port::Sink),
        ],
        flows: vec![FlowUsage {
            name: Some("telemetry".into()),
            item_type: Some("UdpDatagram".into()),
            from: Some(Port::Source.path().into()),
            to: Some(Port::Sink.path().into()),
            metadata: vec!["stream".into()],
            attributes: vec![
                setting("bytesPerFrame", "256.0", Some("B")),
                AttributeUsage {
                    redefines: vec!["release".into()],
                    nested_attributes: vec![setting("period", "0.05", Some("s"))],
                    ..Default::default()
                },
            ],
            ..Default::default()
        }],
        ..Default::default()
    };
    Model::new(vec![Package {
        name: "TwoSwitchDemo".into(),
        imports: ["ScalarValues", "ISQ", "SI", "SysmlStdNet"]
            .into_iter()
            .map(Import::private_star)
            .collect(),
        members: vec![PackageMember::PartUsage(system)],
        ..Default::default()
    }])
}

fn simulation_model(mut authored: Model) -> Result<Model, String> {
    let library = sysml_lift::lift_sysml_units(&[(
        "SysmlStdNet.sysml".into(),
        sysml_net::STD_NET_SYSML.into(),
    )]);
    if !library.parse_errors.is_empty() || !library.unsupported.is_empty() {
        return Err(format!("could not lift network library: {library:#?}"));
    }
    authored.packages.splice(..0, library.model.packages);
    Ok(authored)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().ok_or("provide output SysML path")?;
    if args.next().is_some() {
        return Err("usage: two_switch SYSML".into());
    }
    let model = simulation_model(model())?;
    let spec = elaborate(&model, &ElaborateOptions::default())?;
    if !spec.warnings.is_empty() || spec.links.len() != 3 || spec.streams.len() != 1 {
        return Err(format!("unexpected elaboration result: {:?}", spec.warnings).into());
    }
    let (summary, _) = sysml_net::sim::simulate(spec)?;
    let stream = &summary.streams[0];
    if stream.frames_delivered == 0 || stream.frames_lost != 0 {
        return Err(format!("unexpected delivery result: {stream:?}").into());
    }
    std::fs::write(path, sysml_emit::emit_model(&model))?;
    println!(
        "{}: {} frames delivered",
        stream.name, stream.frames_delivered
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emitted_model_elaborates_to_the_same_spec() {
        let model = simulation_model(model()).unwrap();
        let opts = ElaborateOptions::default();
        let spec = elaborate(&model, &opts).unwrap();
        let emitted = sysml_emit::emit_model(&model);
        let restored =
            sysml_net::elaborate::elaborate_units(&[("two_switch.sysml".into(), emitted)], &opts)
                .unwrap();
        assert_eq!(restored, spec);
        assert!(spec.warnings.is_empty());
    }

    #[test]
    fn invalid_port_reference_is_diagnosed() {
        let mut authored = model();
        let PackageMember::PartUsage(system) = &mut authored.packages[0].members[0] else {
            panic!("expected the system part");
        };
        system.connections[1].to = Some("right.missing".into());
        let spec = elaborate(
            &simulation_model(authored).unwrap(),
            &ElaborateOptions::default(),
        )
        .unwrap();
        assert!(spec
            .warnings
            .iter()
            .any(|warning| warning.contains("trunkLink") && warning.contains("missing")));
        assert_eq!(spec.links.len(), 2);
    }
}
