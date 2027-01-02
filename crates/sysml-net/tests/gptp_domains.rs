//! Several gPTP domains at once: a UTC domain that a GPS receiver keeps (its time may jump) and
//! a monotonic one for sensors, each with its own grandmaster and profile. A node is in one,
//! both or none; its further clocks are subcomponents tied to its Ethernet ports.

use std::cell::RefCell;
use std::rc::Rc;
use sysml_net::capture::{CaptureRecord, CaptureSink, CaptureTimes};
use sysml_net::elaborate::{elaborate_units, ElaborateOptions};
use sysml_net::net::codegen::rust_source;
use sysml_net::net::*;
use sysml_net::sim::{
    simulate, simulate_with_capture, CaptureRequest, ClockSummary, LiveSim, NetSim, RunSummary,
};
use sysml_net::spec::NetSpec;
use sysml_net::view::{self, LiveView};

#[derive(Debug, Clone, Default)]
struct Unit {
    station: EndStation,
}
sysml_net::net_node!(Unit, station: Station);

#[derive(Debug, Clone, Default)]
struct Switch {
    bridge: Bridge,
}
sysml_net::net_node!(Switch, bridge: Bridge);

fn port(name: &str) -> EthPort {
    EthPort {
        name: name.into(),
        ..EthPort::default()
    }
}

fn switch(ports: &[&str]) -> Switch {
    let mut s = Switch::default();
    s.bridge.ports = ports.iter().map(|p| port(p)).collect();
    s
}

fn unit(drift_ppm: f64) -> Unit {
    let mut u = Unit::default();
    u.station.clock.drift_ppm = Some(drift_ppm);
    u
}

fn requirement(id: &str, by: &str, max_offset_s: f64) -> Requirement {
    Requirement {
        id: id.into(),
        by: by.into(),
        kind: RequirementKind::SyncAccuracy {
            max_offset_s: Seconds(max_offset_s),
            settle_time_s: Seconds(1.5),
        },
        evidence: None,
    }
}

fn steady(net: &mut Network, name: &str, from: &str, to: &str) {
    let s = net.stream(name, from, to);
    s.bytes_per_frame = Some(Bytes(4000.0));
    s.release = Some(Release {
        period_s: Some(ms(10.0)),
        ..Release::default()
    });
}

fn domains(net: &mut Network, utc_gm: &str, mono_gm: &str) {
    net.gptp = GptpDomain {
        name: "utc".into(),
        grandmaster: Some(utc_gm.into()),
        time_source: TimeSource::External,
        ..GptpDomain::default()
    };
    net.other_domains.push(GptpDomain {
        name: "mono".into(),
        grandmaster: Some(mono_gm.into()),
        profile: GptpProfile {
            log_sync_interval: -5,
            ..GptpProfile::automotive().in_domain(1)
        },
        ..GptpDomain::default()
    });
    net.requirements = vec![
        requirement("Utc", "utc", 1e-6),
        requirement("Mono", "mono", 1e-6),
    ];
    net.sim = SimulationConfig {
        duration_s: Seconds(4.0),
        warmup_s: Seconds(1.5),
        trace_level: TraceLevel::Events,
        ..SimulationConfig::default()
    };
}

/// Two networks that only the logger is on, through a port and a clock for each.
fn two_networks() -> Network {
    let mut net = Network::new("car");
    net.add_node("gps", unit(20.0));
    net.add_node("cam", unit(-15.0));
    net.add_node("safety", unit(35.0));
    net.add_node("lidar", unit(-5.0));
    let mut logger = unit(10.0);
    logger.station.other_ports = vec![port("eth1")];
    logger.station.other_clocks = vec![PortClock {
        name: "clock1".into(),
        port: "eth1".into(),
        clock: PtpClock {
            drift_ppm: Some(-40.0),
            ..PtpClock::default()
        },
    }];
    net.add_node("logger", logger);
    net.add_node("swa", switch(&["p1", "p2", "p3"]));
    net.add_node("swb", switch(&["p1", "p2", "p3"]));
    net.connect("l1", ("gps", "eth"), ("swa", "p1"));
    net.connect("l2", ("cam", "eth"), ("swa", "p2"));
    net.connect("l3", ("logger", "eth"), ("swa", "p3"));
    net.connect("l4", ("safety", "eth"), ("swb", "p1"));
    net.connect("l5", ("lidar", "eth"), ("swb", "p2"));
    net.connect("l6", ("logger", "eth1"), ("swb", "p3"));
    steady(&mut net, "video", "cam", "logger.eth");
    steady(&mut net, "points", "lidar", "logger.eth1");
    domains(&mut net, "gps", "safety");
    net
}

/// One network that carries both domains; every node follows both on its one clock.
fn one_network() -> Network {
    let mut net = Network::new("car");
    net.add_node("gps", unit(20.0));
    net.add_node("safety", unit(35.0));
    net.add_node("cam", unit(-15.0));
    net.add_node("sw", switch(&["p1", "p2", "p3"]));
    net.connect("l1", ("gps", "eth"), ("sw", "p1"));
    net.connect("l2", ("safety", "eth"), ("sw", "p2"));
    net.connect("l3", ("cam", "eth"), ("sw", "p3"));
    steady(&mut net, "video", "cam", "gps");
    domains(&mut net, "gps", "safety");
    net
}

fn run(net: &Network) -> RunSummary {
    let spec = net.to_spec().unwrap();
    assert_eq!(spec.warnings, Vec::<String>::new());
    let (r, _) = simulate(spec).unwrap();
    assert_eq!(r.warnings, [sysml_ir::checked::WARNING]);
    r
}

fn clock<'a>(r: &'a RunSummary, node: &str, domain: &str) -> &'a ClockSummary {
    r.clocks
        .iter()
        .find(|c| c.node == node && c.domain.as_deref() == Some(domain))
        .unwrap_or_else(|| panic!("no clock of {node} in {domain}"))
}

fn error_of(net: &Network) -> String {
    match simulate(net.to_spec().unwrap()) {
        Ok(_) => panic!("accepted"),
        Err(e) => e,
    }
}

/// The step the GPS makes in the tests of a jumping UTC.
fn with_gps_step(mut net: Network, by_s: f64) -> Network {
    net.gptp.time_steps = vec![TimeStep {
        at_s: Seconds(2.0),
        by_s: Seconds(by_s),
    }];
    net
}

#[test]
fn a_node_with_two_ports_keeps_a_clock_per_network() {
    let r = run(&two_networks());
    for (node, domain, gm) in [
        ("gps", "utc", true),
        ("cam", "utc", false),
        ("logger", "utc", false),
        ("safety", "mono", true),
        ("lidar", "mono", false),
        ("logger", "mono", false),
    ] {
        let c = clock(&r, node, domain);
        assert_eq!(c.is_grandmaster, gm, "{node} {domain}");
        assert_eq!(c.servo_state, "locked", "{node} {domain}");
        assert!(c.max_abs_offset_after_settle_s < 1e-6, "{c:?}");
    }
    // The second clock is its own part with its own crystal.
    let (a, b) = (clock(&r, "logger", "utc"), clock(&r, "logger", "mono"));
    assert_eq!((a.clock.as_deref(), a.drift_ppm), (None, 10.0));
    assert_eq!((b.clock.as_deref(), b.drift_ppm), (Some("clock1"), -40.0));
    // The other network's nodes are not in the domain, and nobody expects them to be.
    assert!(!clock(&r, "lidar", "utc").gptp_member);
    assert!(!r
        .clocks
        .iter()
        .any(|c| c.node == "cam" && c.domain.as_deref() == Some("mono")));
    // Each domain has its own Sync rate: 8 and 32 per second.
    assert!((31..=33).contains(&a.syncs_received), "{a:?}");
    assert!((126..=130).contains(&b.syncs_received), "{b:?}");
    assert!(
        r.requirements.iter().all(|q| q.status.is_pass()),
        "{:?}",
        r.requirements
    );
    assert!(
        r.streams.iter().all(|s| s.frames_delivered >= 249),
        "{:?}",
        r.streams
    );
}

#[test]
fn one_network_carries_two_domains_on_one_clock() {
    let r = run(&one_network());
    for domain in ["utc", "mono"] {
        for node in ["gps", "safety", "cam", "sw"] {
            let c = clock(&r, node, domain);
            assert_eq!(c.clock, None);
            assert_eq!(c.servo_state, "locked", "{node} {domain}");
            assert!(c.max_abs_offset_after_settle_s < 1e-6, "{c:?}");
        }
    }
    assert!(clock(&r, "safety", "mono").is_grandmaster);
    assert!(!clock(&r, "safety", "utc").is_grandmaster);
}

/// What a node of the running network reads from its clock.
#[test]
fn a_clock_shows_the_ptp_time_of_the_domains_that_reach_it() {
    let mut net = two_networks();
    net.domain_mut("utc").unwrap().ptp_epoch_s = 1_700_000_000;
    let mut sim = NetSim::new(net.to_spec().unwrap()).unwrap();
    sim.advance_to(3_000_000_000);
    let at = |node: &str, domain: &str| sim.ptp_time_ns(node, domain);
    let (gps, cam) = (at("gps", "utc").unwrap(), at("cam", "utc").unwrap());
    assert!((gps - cam).abs() < 1_000, "{gps} {cam}");
    assert_eq!(gps / 1_000_000_000, 1_700_000_003);
    // The logger is on both networks.
    let (logger, safety) = (at("logger", "mono").unwrap(), at("safety", "mono").unwrap());
    assert!((logger - safety).abs() < 1_000, "{logger} {safety}");
    assert_eq!(at("cam", "mono"), None);
    assert_eq!(at("nobody", "utc"), None);
    assert!(net.domain_mut("gps").unwrap_err().contains("`gps`"));
}

/// Until a node runs, the record has the offset that the model gives its clock, in seconds.
#[test]
fn a_clock_begins_with_its_own_offset_in_every_domain() {
    let mut net = one_network();
    net.clock_mut("cam").unwrap().start_offset_s = Some(us(700.0));
    net.power_mut("cam").unwrap().on_at_s = Seconds(1.0);
    let (_, obs) = simulate(net.to_spec().unwrap()).unwrap();
    for domain in ["", ".domains[mono]"] {
        let path = format!("car.cam.clock{domain}.trueOffsetFromGm");
        let first = obs.history(&path).unwrap()[0];
        assert_eq!(first.0, 0);
        assert!((first.1 - 700e-6).abs() < 1e-12, "{path}: {first:?}");
        assert!(obs.history(&path).unwrap()[1].0 >= 1_000_000_000);
    }
}

#[test]
fn a_gps_step_moves_only_the_utc_domain() {
    let mut log = with_gps_step(two_networks(), -0.004);
    log.sim.trace_level = TraceLevel::Events;
    let (r, obs) = simulate(log.to_spec().unwrap()).unwrap();
    let pass = |id: &str| {
        r.requirements
            .iter()
            .find(|q| q.id == id)
            .unwrap()
            .status
            .is_pass()
    };
    assert!(!pass("Utc"), "a 4 ms jump breaks 1 us");
    assert!(pass("Mono"));
    assert!(clock(&r, "logger", "utc").max_abs_offset_after_settle_s > 3.9e-3);
    // After the step the UTC clocks follow it.
    let end = |path: &str| obs.history(path).unwrap().last().unwrap().1;
    assert!(end("car.logger.clock.trueOffsetFromGm").abs() < 1e-6);
    assert_eq!(end("car.gps.clock.timeBaseIndicator"), 1.0);

    // The monotonic side of the run is the very same one as without the step.
    let quiet = run(&two_networks());
    for node in ["safety", "lidar", "logger"] {
        assert_eq!(
            format!("{:?}", clock(&r, node, "mono")),
            format!("{:?}", clock(&quiet, node, "mono"))
        );
    }
}

/// The logger's two clocks, read together, are what offline conversion between the domains has.
#[test]
fn the_logger_records_how_the_domains_relate() {
    let r = run(&two_networks());
    let [x] = r.cross_domain.as_slice() else {
        panic!("only the logger is in both: {:?}", r.cross_domain);
    };
    assert_eq!(
        (x.node.as_str(), x.from.as_str(), x.to.as_str()),
        ("logger", "utc", "mono")
    );
    assert!(
        x.samples > 1000 && x.max_abs_error_after_settle_s < 1e-6,
        "{x:?}"
    );

    // One that starts late has its settle time from then on, as each of its clocks has.
    let mut late = two_networks();
    late.power_mut("logger").unwrap().on_at_s = Seconds(2.0);
    let (r, _) = simulate(late.to_spec().unwrap()).unwrap();
    let y = &r.cross_domain[0];
    assert!(y.max_abs_error_after_settle_s < 1e-6, "{y:?}");
    // 0.5 s of the 2.5 s that the other had.
    let share = y.samples as f64 / x.samples as f64;
    assert!((share - 0.2).abs() < 0.01, "{share}");

    // `mono` runs on the safety ECU's crystal, 35 ppm fast: the recorded difference grows.
    let mut net = two_networks();
    net.gptp.time_steps = vec![TimeStep {
        at_s: Seconds(2.0),
        by_s: Seconds(1.0),
    }];
    let (_, obs) = simulate(net.to_spec().unwrap()).unwrap();
    let log = obs.history("car.logger.crossOffset[mono]").unwrap();
    let at = |t: f64| {
        log.iter()
            .rev()
            .find(|(x, _)| *x <= (t * 1e9) as u64)
            .unwrap()
            .1
    };
    assert!((at(1.9) - at(1.5) - 0.4 * 35e-6).abs() < 1e-6);
    // The GPS jump shows as a jump of the pair, once the logger has followed it.
    assert!((at(3.5) - at(1.9) + 1.0).abs() < 1e-3);
}

#[test]
fn applications_release_on_the_time_domain_they_name() {
    let released = |domain: Option<&str>| {
        let mut net = with_gps_step(one_network(), 0.0237);
        let cam: &mut Unit = net
            .node_mut("cam")
            .unwrap()
            .as_any_mut()
            .downcast_mut()
            .unwrap();
        cam.station.time_domain = domain.map(str::to_string);
        simulate(net.to_spec().unwrap()).unwrap().0.streams[0].frames_released
    };
    // 23.7 ms of UTC skipped: two or three more frames are due within the run.
    let (utc, mono) = (released(Some("utc")), released(Some("mono")));
    assert!((2..=3).contains(&(utc - mono)), "utc {utc}, mono {mono}");
    // Without a name: the first domain that reaches the node.
    assert_eq!(released(None), utc);
}

#[derive(Clone, Default)]
struct Collect(Rc<RefCell<Vec<CaptureRecord>>>);

impl CaptureSink for Collect {
    fn record(&mut self, r: &CaptureRecord) -> std::io::Result<()> {
        self.0.borrow_mut().push(r.clone());
        Ok(())
    }
}

/// (message type, domainNumber, bytes) of the gPTP frames at the ports of `net`.
fn ptp(net: &Network, port: &str) -> Vec<(u8, u8, Vec<u8>)> {
    let sink = Collect::default();
    let req = CaptureRequest {
        ports: vec![port.into()],
        sink: Box::new(sink.clone()),
    };
    simulate_with_capture(net.to_spec().unwrap(), None, Some(req)).unwrap();
    let recs = sink.0.borrow();
    recs.iter()
        .map(|r| r.packet.bytes().to_vec())
        .filter(|b| b[12..14] == [0x88, 0xf7])
        .map(|b| (b[14] & 0xf, b[18], b[14..].to_vec()))
        .collect()
}

const SYNC: u8 = 0;
const PDELAY_REQ: u8 = 2;
const FOLLOW_UP: u8 = 8;
const ANNOUNCE: u8 = 11;

#[test]
fn the_wire_carries_both_domains_one_pdelay_and_no_announce() {
    let net = with_gps_step(one_network(), -0.5);
    let msgs = ptp(&net, "*cam*eth*");
    let count = |t: u8, dom: u8| msgs.iter().filter(|m| (m.0, m.1) == (t, dom)).count();
    assert!((30..=33).contains(&count(SYNC, 0)), "{}", count(SYNC, 0));
    assert!((125..=130).contains(&count(SYNC, 1)), "{}", count(SYNC, 1));
    // One Pdelay exchange per second and link end, not one per domain.
    assert_eq!(count(PDELAY_REQ, 1), 0);
    assert!(
        (7..=10).contains(&count(PDELAY_REQ, 0)),
        "{}",
        count(PDELAY_REQ, 0)
    );
    assert!(msgs.iter().all(|m| m.0 != ANNOUNCE));
    // The jump is announced in the UTC domain's Follow_Up only.
    let indicators = |dom: u8| {
        let mut v: Vec<u16> = msgs
            .iter()
            .filter(|m| (m.0, m.1) == (FOLLOW_UP, dom))
            .map(|m| u16::from_be_bytes([m.2[58], m.2[59]]))
            .collect();
        v.dedup();
        v
    };
    assert_eq!((indicators(0), indicators(1)), (vec![0, 1], vec![0]));
}

/// The threshold of one domain's profile takes only that domain down.
#[test]
fn as_capable_is_judged_by_each_domains_profile() {
    let mut net = one_network();
    let p = &mut net.domain_mut("mono").unwrap().profile;
    p.as_capable_static = false;
    p.neighbor_prop_delay_thresh_s = Seconds(1e-12);
    let (r, _) = simulate(net.to_spec().unwrap()).unwrap();
    assert_eq!(clock(&r, "cam", "utc").servo_state, "locked");
    let mono = clock(&r, "cam", "mono");
    assert_eq!(
        (mono.syncs_received, mono.servo_state.as_str()),
        (0, "unlocked")
    );
}

#[test]
fn a_clock_follows_only_the_domains_it_names() {
    let mut net = one_network();
    net.clock_mut("cam").unwrap().domains = vec!["mono".into()];
    let r = run(&net);
    assert_eq!(clock(&r, "cam", "utc").syncs_received, 0);
    assert_eq!(clock(&r, "cam", "mono").servo_state, "locked");
    // A clock keeps the states of its own, also where the main domain does not come.
    let (_, obs) = simulate(net.to_spec().unwrap()).unwrap();
    assert!(obs.history("car.cam.clock.trueOffsetFromGm").unwrap().len() > 100);
    // Its applications use the domain it has.
    assert!(r.streams[0].frames_released >= 249);
    let spec = net.to_spec().unwrap();
    let (r, _) = simulate(spec).unwrap();
    assert!(
        r.requirements.iter().all(|q| q.status.is_pass()),
        "{:?}",
        r.requirements
    );
}

#[test]
fn a_node_can_be_grandmaster_of_both_with_different_clocks() {
    let mut net = two_networks();
    net.gptp.grandmaster = Some("logger".into());
    net.other_domains[0].grandmaster = Some("logger.clock1".into());
    let r = run(&net);
    assert!(clock(&r, "logger", "utc").is_grandmaster);
    assert!(clock(&r, "logger", "mono").is_grandmaster);
    for (node, domain) in [("cam", "utc"), ("lidar", "mono")] {
        assert_eq!(clock(&r, node, domain).servo_state, "locked");
    }
}

#[test]
fn mistakes_are_refused_by_name() {
    let mut net = one_network();
    net.other_domains[0].profile.domain_number = 0;
    assert_eq!(
        error_of(&net),
        "car.mono: domainNumber 0 is already used by `utc`"
    );

    let mut net = one_network();
    net.other_domains[0].name = "utc".into();
    net.requirements.clear();
    assert_eq!(error_of(&net), "car.utc: two gPTP domains are called `utc`");

    let mut net = one_network();
    net.other_domains[0].profile.domain_number = 128;
    assert!(error_of(&net).contains("above 127"));

    let logger = |f: fn(&mut EndStation)| {
        let mut net = two_networks();
        let u: &mut Unit = net
            .node_mut("logger")
            .unwrap()
            .as_any_mut()
            .downcast_mut()
            .unwrap();
        f(&mut u.station);
        error_of(&net)
    };
    assert_eq!(
        logger(|s| s.other_clocks[0].port = "eth7".into()),
        "car.logger.clock1: it is tied to `eth7`, not a port"
    );
    assert_eq!(
        logger(|s| s.time_domain = Some("gps".into())),
        "car.logger.timeDomain: no gPTP domain `gps`"
    );
    assert_eq!(
        logger(|s| s.clock.domains = vec!["x".into()]),
        "car.logger.clock.domains: no gPTP domain `x`"
    );
    let mut net = two_networks();
    net.stream("bad", "cam", "logger.eth9").bytes_per_frame = Some(Bytes(10.0));
    let w = net.to_spec().unwrap().warnings;
    assert!(w[0].contains("`logger` has no port `eth9`"), "{w:?}");
}

/// A station does not forward: a stream to its far port has no route.
#[test]
fn a_named_port_decides_the_route() {
    let mut net = two_networks();
    net.streams[0].listener = "logger.eth1".into();
    let (r, _) = simulate(net.to_spec().unwrap()).unwrap();
    assert!(
        r.warnings.iter().any(|w| w.contains("car.video: no route")),
        "{:?}",
        r.warnings
    );
}

fn round_trip(spec: &NetSpec) {
    let json = serde_json::to_string(spec).unwrap();
    assert_eq!(&serde_json::from_str::<NetSpec>(&json).unwrap(), spec);
    assert_eq!(&Network::from_spec(spec).unwrap().to_spec().unwrap(), spec);
}

#[test]
fn json_import_and_generated_code_keep_everything() {
    let mut net = with_gps_step(two_networks(), 0.25);
    let u: &mut Unit = net
        .node_mut("logger")
        .unwrap()
        .as_any_mut()
        .downcast_mut()
        .unwrap();
    u.station.time_domain = Some("mono".into());
    u.station.clock.domains = vec!["utc".into()];
    net.other_domains[0].grandmaster = Some("logger.clock1".into());
    let spec = net.to_spec().unwrap();
    round_trip(&spec);
    let code = rust_source(&Network::from_spec(&spec).unwrap(), "car", "test").unwrap();
    for part in [
        "net.other_domains",
        "TimeSource::External",
        "TimeStep {",
        "PortClock {",
        "\"logger.clock1\"",
        "\"logger.eth1\"",
        "other_ports",
        "time_domain: Some(",
    ] {
        assert!(code.contains(part), "{part} is not in\n{code}");
    }
}

/// The same system in SysML.
const SYSML: &str = r#"
package Car {
    private import SysmlStdNet::*;
    part def Unit :> EndStation;
    part def Switch :> Bridge { port p1 : EthPort; port p2 : EthPort; port p3 : EthPort; }
    part car : NetworkedSensorSystem {
        part gps : Unit { part :>> clock { :>> driftPpm = 20.0; } }
        part cam : Unit { part :>> clock { :>> driftPpm = -15.0; } }
        part safety : Unit { part :>> clock { :>> driftPpm = 35.0; } }
        part lidar : Unit { part :>> clock { :>> driftPpm = -5.0; } }
        part logger : Unit {
            port eth1 : EthPort;
            attribute :>> timeDomain = "mono";
            part :>> clock { :>> driftPpm = 10.0; }
            part clock1 : PtpClock { :>> ethPort = "eth1"; :>> driftPpm = -40.0; }
        }
        part swa : Switch;
        part swb : Switch;
        part mono : GptpDomain {
            ref :>> grandmaster = safety.clock;
            attribute :>> profile : AutomotiveGptpProfile { :>> domainNumber = 1; :>> logSyncInterval = -5; }
        }
        part utc : GptpDomain {
            ref :>> grandmaster = gps.clock;
            :>> timeSource = TimeSource::external;
            :>> timeStep = 0.25 [s];
            :>> timeStepAt = 2.0 [s];
        }
        interface l1 : EthLink connect gps.eth to swa.p1;
        interface l2 : EthLink connect cam.eth to swa.p2;
        interface l3 : EthLink connect logger.eth to swa.p3;
        interface l4 : EthLink connect safety.eth to swb.p1;
        interface l5 : EthLink connect lidar.eth to swb.p2;
        interface l6 : EthLink connect logger.eth1 to swb.p3;
        #stream flow points of UdpDatagram from lidar.eth to logger.eth1 { :>> bytesPerFrame = 4000.0 [B]; attribute :>> release { :>> period = 0.01 [s]; } }
        satisfy MonoWithin1us by mono;
        part sim : SimulationConfig { :>> duration = 4.0 [s]; :>> warmup = 1.5 [s]; }
    }
    requirement MonoWithin1us : SyncAccuracy { :>> maxOffset = 1.0E-6 [s]; :>> settleTime = 1.5 [s]; }
}
"#;

#[test]
fn sysml_says_the_same() {
    let mut units = sysml_net::reference_units();
    units.retain(|(name, _)| name.contains("StdNet"));
    units.push(("car.sysml".into(), SYSML.into()));
    let mut spec = elaborate_units(&units, &ElaborateOptions::default()).unwrap();
    spec.warnings.retain(|w| !w.starts_with("lift:"));
    assert_eq!(spec.warnings, Vec::<String>::new());
    let rust = with_gps_step(two_networks(), 0.25).to_spec().unwrap();
    // The lowest domainNumber is the main domain, whatever the order in the model.
    assert_eq!(
        (
            &spec.gptp.domain,
            spec.gptp.grandmaster.map(|g| &spec.nodes[g].name)
        ),
        (&rust.gptp.domain, Some(&"gps".to_string()))
    );
    assert_eq!(spec.other_domains[0].profile, rust.other_domains[0].profile);
    let at = |s: &NetSpec, n: &str| s.nodes[s.node_index(n).unwrap()].clone();
    assert_eq!(
        at(&spec, "logger").other_clocks,
        at(&rust, "logger").other_clocks
    );
    assert_eq!(at(&spec, "logger").ports.len(), 2);
    assert_eq!(at(&spec, "logger").time_domain.as_deref(), Some("mono"));
    assert_eq!(spec.streams[0].listener_port, Some(1));
    round_trip(&spec);
    let (r, _) = simulate(spec).unwrap();
    assert!(r.requirements[0].status.is_pass(), "{:?}", r.requirements);
    assert_eq!(clock(&r, "logger", "utc").servo_state, "locked");
    assert!(r.streams[0].frames_delivered >= 249);
}

/// The model shows each clock's own state while it runs.
#[test]
fn a_port_clock_shows_its_live_state() {
    let mut live = sysml_net::sim::LiveSim::new(two_networks()).unwrap();
    live.run_until(3.0).unwrap();
    let st = &live.model().part::<Unit>("logger").unwrap().station;
    let (main, second) = (&st.clock.live, &st.other_clocks[0].clock.live);
    assert_eq!((main.servo_state, second.servo_state), ("locked", "locked"));
    // 8 and 32 Syncs per second.
    assert!((23..=25).contains(&main.syncs), "{main:?}");
    assert!((94..=97).contains(&second.syncs), "{second:?}");
    assert!(second.true_offset_s.abs() < 1e-6, "{second:?}");
    // Its adjustment cancels its own crystal's -40 ppm against the safety ECU's +35.
    assert!((second.freq_adj_ppm - 75.0).abs() < 0.5, "{second:?}");
}

/// The Follow_Up carries the rate of true time against the GPS node's own crystal.
#[test]
fn an_external_source_gives_the_true_rate() {
    let (_, obs) = simulate(two_networks().to_spec().unwrap()).unwrap();
    let ratio = obs
        .history("car.cam.clock.rateRatio")
        .unwrap()
        .last()
        .unwrap()
        .1;
    // cam's crystal is 15 ppm slow; the GPS node's +20 ppm must not show.
    assert!(((ratio - 1.0) * 1e6 - 15.0).abs() < 1.0, "{ratio}");
}

/// Both domains of a node run on its one crystal, so its wander reaches both.
#[test]
fn wander_reaches_every_domain_of_the_crystal() {
    let mut net = one_network();
    net.clock_mut("cam").unwrap().drift_wander_ppm_per_s = 20.0;
    let (_, obs) = simulate(net.to_spec().unwrap()).unwrap();
    let end = |p: &str| obs.history(p).unwrap().last().unwrap().1;
    let utc = end("car.cam.clock.freqAdjPpm");
    let mono = end("car.cam.clock.domains[mono].freqAdjPpm");
    assert!((utc - 15.0).abs() > 10.0, "it wandered: {utc}");
    // `mono` runs 35 ppm fast, whatever the crystal does.
    assert!((mono - utc - 35.0).abs() < 8.0, "utc {utc}, mono {mono}");
}

/// The page draws the rows of the summary: every clock in every domain that reaches it, from a
/// recorded run and from a live one.
#[test]
fn the_page_has_a_row_for_every_clock_and_domain() {
    for net in [one_network(), two_networks()] {
        let spec = net.to_spec().unwrap();
        let (summary, obs) = sysml_net::sim::simulate(spec.clone()).unwrap();
        let recorded = view::from_run(&spec, &summary, &obs, 50).unwrap();
        let mut live = LiveSim::new(net).unwrap();
        let mut page = LiveView::new(&live, 50);
        let rows = page.advance(&mut live, 50).unwrap();

        let name = |c: &view::VClock| (recorded.nodes[c.node].name.clone(), c.domain.clone());
        let mut drawn: Vec<_> = recorded.clocks.iter().map(name).collect();
        let summed = summary
            .clocks
            .iter()
            .filter(|c| c.is_grandmaster || c.syncs_received > 0);
        let mut summed: Vec<_> = summed.map(|c| (c.node.clone(), c.domain.clone())).collect();
        drawn.retain(|(_, domain)| domain.is_some());
        drawn.sort();
        summed.sort();
        assert_eq!(drawn, summed);

        let last = rows.len() - 1;
        for (i, c) in recorded
            .clocks
            .iter()
            .enumerate()
            .filter(|(_, c)| c.domain.is_some())
        {
            let (node, domain) = (&recorded.nodes[c.node].name, c.domain.as_deref().unwrap());
            let sum = clock(&summary, node, domain);
            assert_eq!(c.grandmaster, sum.is_grandmaster, "{node} in {domain}");
            let state = &recorded.servo_states[c.servo[last] as usize];
            assert_eq!(state, &sum.servo_state, "{node} in {domain}");
            assert_eq!(rows[last].servo[i], c.servo[last], "{node} in {domain}");
            let (seen, max) = (rows[last].offset_max_s[i], c.offset_max_s[last]);
            assert!(
                (seen - max).abs() < 1e-7,
                "{node} in {domain}: {seen}, {max}"
            );
        }
    }
}

/// The domain numbers of the port times beside the records of `port`.
fn domains_of_port_times(net: &Network, port: &str) -> Vec<u8> {
    struct Domains(Rc<RefCell<Vec<u8>>>);
    impl CaptureSink for Domains {
        fn record(&mut self, _: &CaptureRecord) -> std::io::Result<()> {
            unreachable!("the run gives the times")
        }
        fn record_with_times(&mut self, _: &CaptureRecord, t: CaptureTimes) -> std::io::Result<()> {
            assert_eq!(t.host_utc_ns, None, "nobody asked for it");
            self.0.borrow_mut().push(t.port_tai.unwrap().0);
            Ok(())
        }
    }
    let seen = Rc::new(RefCell::new(Vec::new()));
    let request = CaptureRequest {
        ports: vec![format!("*.{port}")],
        sink: Box::new(Domains(seen.clone())),
    };
    simulate_with_capture(net.to_spec().unwrap(), None, Some(request)).unwrap();
    let mut seen = seen.take();
    seen.dedup();
    seen
}

/// Of the clock that is tied to the port, and where one clock has two domains, of the one that the
/// applications of the node use.
#[test]
fn a_captured_packet_has_the_time_of_the_domain_of_its_port() {
    let net = two_networks();
    assert_eq!(domains_of_port_times(&net, "logger.eth"), [0]);
    assert_eq!(domains_of_port_times(&net, "logger.eth1"), [1]);
    for (domain, number) in [("utc", 0), ("mono", 1)] {
        let mut net = one_network();
        let cam = net.part_mut::<Unit>("cam").unwrap();
        cam.station.time_domain = Some(domain.into());
        assert_eq!(domains_of_port_times(&net, "cam.eth"), [number]);
    }
}

/// Ten computers start to send at the same moments, one after the other as they were added.
#[test]
fn captured_packets_of_one_moment_are_in_the_order_they_happened() {
    let names: Vec<String> = (0..10).map(|i| format!("cam{i}")).collect();
    let mut net = Network::new("car");
    let ports: Vec<String> = (0..10).map(|i| format!("p{i}")).collect();
    let ports: Vec<&str> = ports.iter().map(String::as_str).chain(["out"]).collect();
    net.add_node("sw", switch(&ports));
    net.add_node("ecu", unit(0.0));
    net.connect("l", ("ecu", "eth"), ("sw", "out"));
    for (i, name) in names.iter().enumerate() {
        let mut cam = unit(0.0);
        cam.station.clock.start_offset_s = Some(Seconds(0.0));
        net.add_node(name, cam);
        net.connect(&format!("l{i}"), (name, "eth"), ("sw", ports[i]));
        steady(&mut net, &format!("video{i}"), name, "ecu");
    }
    net.sim.duration_s = ms(50.0);
    net.sim.warmup_s = Seconds(0.0);
    let seen = Collect::default();
    let request = CaptureRequest {
        ports: vec!["*.cam*.eth".into()],
        sink: Box::new(seen.clone()),
    };
    simulate_with_capture(net.to_spec().unwrap(), None, Some(request)).unwrap();
    let records = seen.0.take();
    let together: Vec<_> = records
        .chunk_by(|a, b| a.time == b.time)
        .filter(|c| c.len() == 10)
        .collect();
    assert!(together.len() > 5, "{} moments", together.len());
    for moment in together {
        let order: Vec<_> = moment.iter().map(|r| r.port.to_string()).collect();
        let expected: Vec<_> = names.iter().map(|n| format!("car.{n}.eth")).collect();
        assert_eq!(order, expected);
    }
}
