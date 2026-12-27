//! A switch whose gPTP runs on a small management controller behind its internal port, `port0`.
//! One CPU serves six ports and two time domains, so anything that holds it up reaches every
//! clock: at 2 s it closes the diagnosis port and saves that (a flash sector blocks the CPU), at
//! 4 s it writes new firmware sector by sector and reboots. The cameras' data goes on throughout.
//!
//! `network!` has rustc check the structure: a cable, stream or controller event that names a port
//! or rule the network does not have is a compile error.
use sysml_net::net::reference::EcuPart;
use sysml_net::net::{
    ms, ns, Bridge, Bytes, Dist, DistKind, GptpDomain, GptpProfile, ManagementEventKind, Network,
    Packetization, Release, RequirementKind, Seconds, SwitchManagement, TcamAction,
};

fn management() -> SwitchManagement {
    SwitchManagement {
        // Housekeeping: links, counters, temperature.
        background_period_s: Some(ms(20.0)),
        background_work: Dist {
            kind: DistKind::Uniform,
            mean: ms(2.0),
            spread: ms(1.0),
            ..Dist::default()
        },
        boot_time_s: Seconds(1.0),
        ..SwitchManagement::default()
    }
}

fn every(period_s: f64) -> Option<Release> {
    Some(Release {
        period_s: Some(Seconds(period_s)),
        ..Release::default()
    })
}

sysml_net::network! {
    pub fn managed_switch() -> Network = "zone";
    nodes {
        sw: Bridge [p1, p2, p3, p4, p5, p6] {
            set { management = Some(management()); }
            // The rule the controller switches on: nothing tagged gets in at the diagnosis port.
            rule diagnosisClosed on [p6] {
                offset = 12;
                value = vec![0x81, 0x00];
                mask = vec![0xff, 0xff];
                action = TcamAction::Drop;
            }
            off [diagnosisClosed];
            event closeDiagnosis enables [diagnosisClosed] disables [] {
                kind = ManagementEventKind::SettingsUpdate;
                at_s = Seconds(2.0);
                table_writes = 16;
            }
            event newFirmware enables [] disables [] {
                kind = ManagementEventKind::FirmwareUpdate;
                at_s = Seconds(4.0);
                image_b = Bytes(64.0 * 1024.0);
            }
        }
        ecu: EcuPart [eth] { set { ecu.station.clock.drift_ppm = Some(4.0); } }
        gps: EcuPart [eth] { set { ecu.station.clock.drift_ppm = Some(-12.0); } }
        cam1: EcuPart [eth] { set { ecu.station.clock.drift_ppm = Some(35.0); } }
        cam2: EcuPart [eth] { set { ecu.station.clock.drift_ppm = Some(-40.0); } }
        logger: EcuPart [eth] { set { ecu.station.clock.drift_ppm = Some(22.0); } }
        tester: EcuPart [eth] { set { ecu.station.clock.drift_ppm = Some(-18.0); } }
    }
    links {
        ecu: ecu.eth <-> sw.p1 { propagation_delay_s = ns(50.0); }
        gps: gps.eth <-> sw.p2 { propagation_delay_s = ns(50.0); }
        cam1: cam1.eth <-> sw.p3 { propagation_delay_s = ns(50.0); }
        cam2: cam2.eth <-> sw.p4 { propagation_delay_s = ns(50.0); }
        logger: logger.eth <-> sw.p5 { propagation_delay_s = ns(50.0); }
        tester: tester.eth <-> sw.p6 { propagation_delay_s = ns(50.0); }
    }
    streams {
        cam1Data: cam1.eth -> ecu.eth { release = every(0.02); }
        cam2Data: cam2.eth -> ecu.eth { release = every(0.02); }
        testerData: tester.eth -> logger.eth { release = every(0.05); }
    }
    satisfy {
        cam1DataDelivered: cam1Data = RequirementKind::StreamDeadline { max_loss_ratio: 0.0 };
        cam2DataDelivered: cam2Data = RequirementKind::StreamDeadline { max_loss_ratio: 0.0 };
    }
    with |net| { traffic_and_time(net) }
}

fn traffic_and_time(net: &mut Network) {
    for stream in &mut net.streams {
        stream.bytes_per_frame = Some(Bytes(20_000.0));
        stream.deadline_s = Some(ms(5.0));
        stream.packetization = Some(Packetization::default());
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
    net.sim.duration_s = Seconds(10.0);
    net.sim.warmup_s = Seconds(1.0);
}

sysml_net::sysml_checks!(managed_switch);
