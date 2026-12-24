//! A switch whose gPTP runs on a small management controller behind its internal port, `port0`.
//! One CPU serves six ports and two time domains, so anything that holds it up reaches every
//! clock: at 2 s it closes the diagnosis port and saves that (a flash sector blocks the CPU), at
//! 4 s it writes new firmware sector by sector and reboots. The cameras' data goes on throughout.
use sysml_net::net::reference::EcuPart;
use sysml_net::net::{
    Bridge, Dist, DistKind, GptpDomain, GptpProfile, ManagementEvent, ManagementEventKind, Network,
    Packetization, Release, RequirementKind, SwitchManagement, TcamAction, TcamRule,
};

/// The rule the controller switches on: nothing tagged gets in at the diagnosis port.
const CLOSED: &str = "diagnosisClosed";

fn management() -> SwitchManagement {
    SwitchManagement {
        // Housekeeping: links, counters, temperature.
        background_period_s: Some(0.02),
        background_work: Dist {
            kind: DistKind::Uniform,
            mean: 2e-3,
            spread: 1e-3,
            ..Dist::default()
        },
        boot_time_s: 1.0,
        inactive_rules: vec![CLOSED.into()],
        events: vec![
            ManagementEvent {
                name: "closeDiagnosis".into(),
                kind: ManagementEventKind::SettingsUpdate,
                at_s: 2.0,
                enable_rules: vec![CLOSED.into()],
                table_writes: 16,
                ..ManagementEvent::default()
            },
            ManagementEvent {
                name: "newFirmware".into(),
                kind: ManagementEventKind::FirmwareUpdate,
                at_s: 4.0,
                image_b: 64.0 * 1024.0,
                ..ManagementEvent::default()
            },
        ],
        ..SwitchManagement::default()
    }
}

pub fn managed_switch() -> Network {
    let mut net = Network::new("zone");
    net.add_node(
        "sw",
        Bridge {
            tcam: vec![TcamRule {
                name: CLOSED.into(),
                ingress_ports: vec!["p6".into()],
                match_envelope: false,
                normalize_untagged: false,
                counter: None,
                ingress_vlan: None,
                offset: 12,
                value: vec![0x81, 0x00],
                mask: vec![0xff, 0xff],
                action: TcamAction::Drop,
            }],
            management: Some(management()),
            ..Bridge::with_ports(6)
        },
    );
    let nodes = [
        ("ecu", 4.0),
        ("gps", -12.0),
        ("cam1", 35.0),
        ("cam2", -40.0),
        ("logger", 22.0),
        ("tester", -18.0),
    ];
    for (i, (name, drift_ppm)) in nodes.into_iter().enumerate() {
        let mut ecu = EcuPart::default();
        ecu.ecu.station.clock.drift_ppm = Some(drift_ppm);
        net.add_node(name, ecu);
        let port = format!("p{}", i + 1);
        net.connect(name, (name, "eth"), ("sw", &port))
            .propagation_delay_s = 50e-9;
    }
    for (from, to, period_s) in [
        ("cam1", "ecu", 0.02),
        ("cam2", "ecu", 0.02),
        ("tester", "logger", 0.05),
    ] {
        let name = format!("{from}Data");
        let stream = net.stream(&name, from, to);
        stream.bytes_per_frame = Some(20_000.0);
        stream.deadline_s = Some(0.005);
        stream.release = Some(Release {
            period_s: Some(period_s),
            ..Release::default()
        });
        stream.packetization = Some(Packetization::default());
    }
    for cam in ["cam1Data", "cam2Data"] {
        let max_loss_ratio = 0.0;
        let kind = RequirementKind::StreamDeadline { max_loss_ratio };
        net.satisfy(&format!("{cam}Delivered"), cam, kind);
    }
    // Sensors and ECU on a monotonic time, the logger's UTC from the GPS receiver.
    net.gptp.name = "mono".into();
    net.gptp.grandmaster = Some("ecu".into());
    net.gptp.profile.log_sync_interval = -4;
    net.other_domains.push(GptpDomain {
        name: "utc".into(),
        grandmaster: Some("gps".into()),
        profile: GptpProfile {
            log_sync_interval: -3,
            ..GptpProfile::default().in_domain(1)
        },
        ..GptpDomain::default()
    });
    net.sim.duration_s = 10.0;
    net.sim.warmup_s = 1.0;
    net
}
