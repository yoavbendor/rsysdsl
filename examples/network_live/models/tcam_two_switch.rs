//! A synthetic two-switch network that classifies and rewrites tagged UDP.
use sysml_net::net::reference::EcuPart;
use sysml_net::net::{
    Bridge, Network, Packetization, Release, RequirementKind, TcamAction, TcamRule, TraceLevel,
};

pub fn tcam_two_switch() -> Network {
    let mut net = Network::new("demo");
    let mut talker = EcuPart::default();
    talker.ecu.station.eth.native_vlan = 101;
    net.add_node("talker", talker);
    net.add_node("listener", EcuPart::default());
    for (name, input, output, queue) in [("sw1", 101, 202, 6), ("sw2", 202, 303, 4)] {
        net.add_node(
            name,
            Bridge {
                tcam: vec![rewrite_udp(input, output, queue)],
                tcam_only: true,
                ..Bridge::with_ports(2)
            },
        );
    }
    net.connect("source", ("talker", "eth"), ("sw1", "p1"));
    net.connect("trunk", ("sw1", "p2"), ("sw2", "p1"))
        .propagation_delay_s = 50e-9;
    net.connect("destination", ("sw2", "p2"), ("listener", "eth"));

    let stream = net.stream("telemetry", "talker", "listener");
    stream.bytes_per_frame = Some(512.0);
    stream.deadline_s = Some(0.001);
    stream.release = Some(Release {
        period_s: Some(0.05),
        phase_s: 0.01,
        ..Release::default()
    });
    stream.packetization = Some(Packetization {
        pcp: 5,
        vlan_tagged: true,
        ..Packetization::default()
    });
    net.satisfy(
        "TelemetryDelivered",
        "telemetry",
        RequirementKind::StreamDeadline {
            max_loss_ratio: 0.0,
        },
    );
    net.sim.duration_s = 0.25;
    net.sim.warmup_s = 0.0;
    net.sim.trace_level = TraceLevel::Full;
    net
}

fn rewrite_udp(input_vid: u16, output_vid: u16, queue: u8) -> TcamRule {
    let [vid_high, vid_low] = input_vid.to_be_bytes();
    let mut value = vec![0; 16];
    let mut mask = vec![0; 16];
    // Starting at byte 12, match the VLAN TPID, VID and inner IPv4 EtherType.
    value[..6].copy_from_slice(&[0x81, 0, vid_high, vid_low, 0x08, 0]);
    mask[..6].copy_from_slice(&[0xff, 0xff, 0x0f, 0xff, 0xff, 0xff]);
    value[15] = 17; // IPv4 Protocol at byte 27 is UDP.
    mask[15] = 0xff;
    TcamRule {
        name: "tagged_udp".into(),
        ingress_ports: vec!["p1".into()],
        match_envelope: false,
        normalize_untagged: false,
        counter: None,
        ingress_vlan: None,
        offset: 12,
        value,
        mask,
        action: TcamAction::Forward {
            port: "p2".into(),
            queue: Some(queue),
            vlan: Some(output_vid),
        },
    }
}
