//! Two sources, each multicasting to two displays over 100 Mb/s links, and a free switch port.
//! In a rolling page, raise a source's load until the displays' switch ports drop frames, then
//! give those links a higher speed.
use sysml_net::net::reference::EcuPart;
use sysml_net::net::{
    mbps, ms, ns, Bridge, Bytes, Egress, Network, Packetization, Release, RequirementKind, Seconds,
};

pub fn multicast_fanout() -> Network {
    let mut net = Network::new("fanout");
    net.add_node(
        "sw",
        Bridge {
            egress: Egress {
                queue_capacity_b: Some(Bytes(64_000.0)),
                ..Egress::default()
            },
            ..Bridge::with_ports(6)
        },
    );
    for (i, name) in ["cam1", "cam2", "display1", "display2"]
        .into_iter()
        .enumerate()
    {
        let mut ecu = EcuPart::default();
        ecu.ecu.station.eth.link_speed_bps = mbps(100.0);
        net.add_node(name, ecu);
        let port = format!("p{}", i + 1);
        net.connect(name, (name, "eth"), ("sw", &port))
            .propagation_delay_s = ns(50.0);
    }
    net.add_node("spare", EcuPart::default());
    for (cam, phase_s) in [("cam1", 0.0), ("cam2", 0.001)] {
        for display in ["display1", "display2"] {
            let name = format!("{cam}To{display}");
            let stream = net.stream(&name, cam, display);
            stream.group = Some(cam.into());
            stream.bytes_per_frame = Some(Bytes(10_000.0));
            stream.deadline_s = Some(ms(5.0));
            stream.release = Some(Release {
                period_s: Some(ms(10.0)),
                phase_s: Seconds(phase_s),
                ..Release::default()
            });
            stream.packetization = Some(Packetization::default());
            net.satisfy(
                &format!("{name}Delivered"),
                &name,
                RequirementKind::StreamDeadline {
                    max_loss_ratio: 0.0,
                },
            );
        }
    }
    net.gptp.grandmaster = Some("sw".into());
    net.sim.duration_s = Seconds(2.0);
    net.sim.warmup_s = Seconds(0.0);
    net
}

sysml_net::sysml_checks!(multicast_fanout);
