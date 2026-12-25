use std::sync::{Arc, Mutex};

use sysml_net::capture::{CaptureRecord, CaptureSink, Direction};
use sysml_net::net::reference::EcuPart;
use sysml_net::net::*;
use sysml_net::sim::LiveSim;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<CaptureRecord>>>);

impl CaptureSink for Capture {
    fn record(&mut self, record: &CaptureRecord) -> std::io::Result<()> {
        self.0.lock().unwrap().push(record.clone());
        Ok(())
    }
}

fn model() -> Network {
    let mut net = Network::new("clockNet");
    let mut bridge = Bridge::with_ports(2);
    bridge.clock.start_offset_s = Some(Seconds(0.0));
    bridge.clock.drift_ppm = Some(0.0);
    net.add_node("gm", bridge);
    for (name, port) in [("active", "p1"), ("spare", "p2")] {
        let mut ecu = EcuPart::default();
        ecu.ecu.station.clock.start_offset_s = Some(ns(64.0));
        ecu.ecu.station.clock.drift_ppm = Some(0.0);
        net.add_node(name, ecu);
        net.connect(name, ("gm", port), (name, "eth"))
            .propagation_delay_s = ns(50.0);
    }
    net.gptp.grandmaster = Some("gm".into());
    net.gptp.profile.domain_number = 9;
    net.gptp.sync_links.push(GptpSyncLink {
        link: "active".into(),
        master: "gm".into(),
        master_log_pdelay: Some(-5),
        slave_log_pdelay: Some(-2),
    });
    net.sim.duration_s = Seconds(2.0);
    net.sim.warmup_s = Seconds(0.0);
    net.satisfy(
        "SyncWithin1us",
        "gptp",
        RequirementKind::SyncAccuracy {
            max_offset_s: us(1.0),
            settle_time_s: ms(500.0),
        },
    );
    net
}

#[test]
fn static_timing_links_select_participants_and_independent_delay_intervals() {
    let source = model().to_spec().unwrap();
    let model = Network::from_spec(&source).unwrap();
    assert_eq!(model.to_spec().unwrap(), source);
    let mut live = LiveSim::new(model).unwrap();
    let capture = Capture::default();
    live.capture_ports(&[], Box::new(capture.clone()));
    let summary = live.finish().unwrap();
    live.finish_capture().unwrap();
    assert!(summary.status.is_pass());
    let active = summary
        .clocks
        .iter()
        .find(|clock| clock.node == "active")
        .unwrap();
    let spare = summary
        .clocks
        .iter()
        .find(|clock| clock.node == "spare")
        .unwrap();
    assert!(active.gptp_member && active.syncs_received > 0);
    assert!(!spare.gptp_member && spare.syncs_received == 0);
    let requests = |path| {
        summary
            .ports
            .iter()
            .find(|p| p.path == path)
            .unwrap()
            .pdelay
            .as_ref()
            .map(|p| p.requests)
    };
    let master = requests("clockNet.gm.egress[p1]").unwrap();
    let slave = requests("clockNet.active.egress[eth]").unwrap();
    assert!(
        master >= 60 && (7..=9).contains(&slave),
        "{master} vs {slave}"
    );
    assert!(requests("clockNet.gm.egress[p2]").is_none());
    let records = capture.0.lock().unwrap();
    assert!(records
        .iter()
        .all(|r| r.port != "clockNet.gm.p2" && r.port != "clockNet.spare.eth"));
    let sync = records
        .iter()
        .find(|r| {
            r.port == "clockNet.gm.p1"
                && r.direction == Direction::Egress
                && r.packet.bytes()[12..14] == [0x88, 0xf7]
                && r.packet.bytes()[14] & 0x0f == 0
        })
        .unwrap();
    assert_eq!(sync.packet.bytes()[18], 9);
}

#[test]
fn contradictory_and_disconnected_timing_links_are_rejected() {
    let mut reverse = model();
    reverse.gptp.sync_links[0].master = "active".into();
    assert!(LiveSim::new(reverse)
        .err()
        .unwrap()
        .contains("conflicting timing roles"));

    let mut unknown = model();
    unknown.gptp.sync_links[0].link = "missing".into();
    assert!(LiveSim::new(unknown)
        .err()
        .unwrap()
        .contains("unknown timing link"));

    let mut disconnected = model();
    disconnected.add_node("other", Bridge::with_ports(1));
    disconnected.add_node("otherSlave", EcuPart::default());
    disconnected.connect("island", ("other", "p1"), ("otherSlave", "eth"));
    disconnected.gptp.sync_links.push(GptpSyncLink {
        link: "island".into(),
        master: "other".into(),
        master_log_pdelay: None,
        slave_log_pdelay: None,
    });
    assert!(LiveSim::new(disconnected)
        .err()
        .unwrap()
        .contains("unreachable"));
}
