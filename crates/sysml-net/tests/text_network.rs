//! `net Name { ... }`: what the text says is in the network, in its SysML and in its run; what
//! the language does not have is an error with its line.

use sysml_ir::Verdict;
use sysml_net::check::{check_all, Finding, Severity};
use sysml_net::elaborate::{elaborate_units, ElaborateOptions};
use sysml_net::net::text::{check, parse};
use sysml_net::net::*;
use sysml_net::sim::{LiveSim, RunSummary};
use sysml_net::spec::NetSpec;

/// Every word of the language.
const FULL: &str = r#"
// A network with everything.
net FullZonal {
  duration 2.5 [s]
  warmup 250 ms; seed 42
  trace full
  gptp grandmaster central kp 0.6 ki 0.05 sync_interval 250 [ms]
  sync_domain backup domain 1 gm safety log_sync -2

  sensor camFront [eth: 1 Gbps vlan 100] {
    drift_ppm 12.5
    start_offset -15 [us]
    shaper 400 Mbps
    queue_capacity 65_536
    allow "ip_clash:external camera"
    port eth vlan 100 vlan 200 mac "02:00:00:00:01:01" ip "10.0.1.1"
  }
  ecu central [p0, p1: 1 Gbps vlan 100 shaper 800 Mbps]
  mcu safety [eth: 100 Mbps vlan 200] { drift_ppm -5.0 }
  actuator brake [eth: 100 Mbps vlan 200]
  station diag [eth: 500 Kbps vlan 300]

  bridge swMain [a b c d e: 1 Gbps vlan 100 vlan 200 vlan 300] {
    kind transparent
    forwarding cut_through
    shared_buffer 524288
    queue_capacity 32768
    loop_protection stp
    management 4000
    allow "buffer_overflow_risk:checked by bench"
    rule dropDiag [c] vlan 300 pcp 1 -> drop
    rule redirCam [a] vlan 100 -> redirect b
    rule reqSafety pcp 6 -> requeue 5
    rule rest -> requeue 0
  }
  switch swBackup [u v: 1 Gbps vlan 200] {
    kind time_aware
    forwarding store_and_forward
    loop_protection none
    management
  }

  link l1 camFront.eth <-> swMain.a delay 40 [ns] allow "link_overload:short harness"
  link l2 swMain.b -- central.p0 delay 100 [ns]
  link l3 swMain.c <-> safety.eth
  link l4 swMain.d <-> swBackup.u delay 30 [ns]
  link l5 swBackup.v <-> brake.eth delay 20 [ns]
  link l6 swMain.e <-> diag.eth delay 20 [ns]

  stream camVideo camFront.eth -> central.p0 vlan 100 pcp 5 {
    bytes 14000
    udp_payload 1350
    period 10 [ms]
    phase 500 [us]
    deadline 8 [ms]
    active_fraction 0.8
    lines 32
    group "video"
    ip v6
    pattern single_burst
  }
  stream brakeCmd safety.eth -> brake.eth vlan 200 pcp 6 { bytes 256; pattern perLineBurst }
  stream heartbeat diag.eth -> central.p0 vlan 300 { bytes 64; period 100 ms; broadcast; pattern paced; ip v4 }

  mipi frontCsi from camFront to central.csi0 fps 60 bytes 1_000_000 transfer 12 [ms] fifo 8
  pipeline detect on central in frontCsi emit heartbeat proc 3 [ms] inflight 4
  pipeline track on central in camVideo
  service BrakeSvc id 101 provider safety subs brake offer_at 10 [ms]

  req R_SYNC : sync_accuracy max_offset 500 [ns] settle 1 [s]
  req R_BACKUP: sync_accuracy domain backup max_offset 2 us
  req R_DEADLINE stream_deadline camVideo max_loss 0.01
}
"#;

fn through_sysml(net: &Network) -> NetSpec {
    let text = net.to_sysml().unwrap();
    let units = [
        ("SysmlStdNet.sysml".into(), sysml_net::STD_NET_SYSML.into()),
        ("text.sysml".into(), text.clone()),
    ];
    elaborate_units(&units, &ElaborateOptions::default()).unwrap_or_else(|e| panic!("{e}\n{text}"))
}

/// Nothing is lost between the text, its SysML and what the simulator gets.
#[test]
fn the_sysml_of_a_text_is_the_same_network() {
    let net = parse(FULL).unwrap();
    let direct = net.to_spec().unwrap();
    assert_eq!(direct.warnings, Vec::<String>::new());
    let through = through_sysml(&net);
    if direct != through {
        let lines = |spec: &NetSpec| format!("{spec:#?}");
        for (a, b) in lines(&direct).lines().zip(lines(&through).lines()) {
            assert_eq!(a, b);
        }
        panic!("the specs differ");
    }
}

fn bridge<'a>(net: &'a Network, name: &str) -> &'a Bridge {
    net.part(name).unwrap()
}

#[test]
fn what_the_text_says_of_the_whole_network_is_in_it() {
    let net = parse(FULL).unwrap();
    assert_eq!(net.name, "FullZonal");
    assert_eq!(net.sim.duration_s, Seconds(2.5));
    assert_eq!(net.sim.warmup_s, Seconds(0.25));
    assert_eq!(net.sim.seed, 42);
    assert_eq!(net.sim.trace_level, TraceLevel::Full);
    assert_eq!(net.gptp.grandmaster.as_deref(), Some("central"));
    assert_eq!(net.gptp.profile.log_sync_interval, -2);
    let backup = &net.other_domains[0];
    assert_eq!(backup.name, "backup");
    assert_eq!(backup.grandmaster.as_deref(), Some("safety"));
    assert_eq!(backup.profile.domain_number, 1);
    assert_eq!(backup.profile.log_sync_interval, -2);
    let link = &net.links[0];
    assert_eq!(link.propagation_delay_s, ns(40.0));
    assert_eq!(link.allow[0].check, "link_overload");
    assert_eq!(link.allow[0].reason, "short harness");
    // The library's delay where the text gives none.
    assert_eq!(
        net.links[2].propagation_delay_s,
        Link::default().propagation_delay_s
    );
    let limits: Vec<_> = net
        .requirements
        .iter()
        .map(|r| (r.by.as_str(), &r.kind))
        .collect();
    let sync = |max_offset_s, settle_time_s| RequirementKind::SyncAccuracy {
        max_offset_s,
        settle_time_s,
    };
    let deadline = RequirementKind::StreamDeadline {
        max_loss_ratio: 0.01,
    };
    let expected = [
        ("gptp", &sync(ns(500.0), Seconds(1.0))),
        ("backup", &sync(us(2.0), ms(500.0))),
        ("camVideo", &deadline),
    ];
    assert_eq!(limits, expected);
}

#[test]
fn what_the_text_says_of_the_stations_is_in_them() {
    let net = parse(FULL).unwrap();
    let cam = &net.part::<Sensor>("camFront").unwrap().station;
    assert_eq!(cam.clock.drift_ppm, Some(12.5));
    assert_eq!(cam.clock.start_offset_s, Some(us(-15.0)));
    assert_eq!((cam.clock.servo.kp, cam.clock.servo.ki), (0.6, 0.05));
    assert_eq!(cam.nic.shaping_rate_bps, Some(mbps(400.0)));
    assert_eq!(cam.egress.queue_capacity_b, Some(Bytes(65536.0)));
    assert_eq!(cam.eth.vlans, [100, 200]);
    assert_eq!(cam.eth.native_vlan, 100);
    assert_eq!(cam.eth.mac, Some([2, 0, 0, 0, 1, 1]));
    assert_eq!(cam.eth.ip, Some("10.0.1.1".parse().unwrap()));
    assert_eq!(cam.eth.allow[0].check, "ip_clash");
    let central = &net.part::<Ecu>("central").unwrap().station;
    assert_eq!(
        (
            central.eth.name.as_str(),
            central.other_ports[0].name.as_str()
        ),
        ("p0", "p1")
    );
    assert_eq!(central.nic.shaping_rate_bps, Some(mbps(800.0)));
    assert_eq!(
        net.part::<Mcu>("safety").unwrap().station.clock.drift_ppm,
        Some(-5.0)
    );
    assert!(net.part::<Actuator>("brake").is_some());
    let diag = net.part::<EndStation>("diag").unwrap();
    assert_eq!(diag.eth.link_speed_bps, kbps(500.0));
}

/// The port `eth` is the main one wherever it stands; without one, the first is.
#[test]
fn the_main_port_of_a_station_is_eth_or_the_first() {
    let net = parse("net N {\n  ecu a [aux eth]\n  ecu b [p0 p1]\n}").unwrap();
    let ports = |i: usize| {
        let (ports, _) = net.nodes[i].part.device().ports_and_clock();
        ports.iter().map(|p| p.name.as_str()).collect::<Vec<_>>()
    };
    assert_eq!((ports(0), ports(1)), (vec!["eth", "aux"], vec!["p0", "p1"]));
}

#[test]
fn what_the_text_says_of_the_switches_is_in_them() {
    let net = parse(FULL).unwrap();
    let main = bridge(&net, "swMain");
    assert_eq!(main.kind, BridgeKind::Transparent);
    assert_eq!(main.forwarding, ForwardingMode::CutThrough);
    assert_eq!(main.loop_protection, LoopProtection::Stp);
    assert_eq!(main.shared_buffer_b, Some(Bytes(524288.0)));
    assert_eq!(main.egress.queue_capacity_b, Some(Bytes(32768.0)));
    assert_eq!(main.allow[0].check, "buffer_overflow_risk");
    assert_eq!(main.clock.servo.kp, 0.6);
    let controller = main.management.as_ref().unwrap();
    assert_eq!(controller.ptp_receive.mean, us(250.0));
    assert_eq!(controller.ptp_transmit.mean, us(250.0));
    let rules: Vec<_> = (main.tcam.iter())
        .map(|r| {
            (
                r.name.as_str(),
                r.offset,
                r.value.as_slice(),
                r.mask.as_slice(),
                &r.action,
            )
        })
        .collect();
    let to_b = TcamAction::Forward {
        port: "b".into(),
        queue: None,
        vlan: None,
    };
    let all = [0xff, 0xff];
    let (of_300_1, of_100, of_6) = ([0x81, 0, 0x21, 0x2c], [0x81, 0, 0, 100], [0x81, 0, 0xc0, 0]);
    let mask = |a, b| [all[0], all[1], a, b];
    let expected: [(_, _, &[u8], &[u8], _); 4] = [
        (
            "dropDiag",
            12,
            &of_300_1,
            &mask(0xef, 0xff),
            &TcamAction::Drop,
        ),
        ("redirCam", 12, &of_100, &mask(0x0f, 0xff), &to_b),
        (
            "reqSafety",
            12,
            &of_6,
            &mask(0xe0, 0),
            &TcamAction::SetQueue(5),
        ),
        ("rest", 0, &[0], &[0], &TcamAction::SetQueue(0)),
    ];
    assert_eq!(rules, expected);
    assert_eq!(main.tcam[0].ingress_ports, ["c"]);
    assert!(main.tcam[2].ingress_ports.is_empty());
    let backup = bridge(&net, "swBackup");
    assert_eq!(backup.management, Some(SwitchManagement::default()));
    assert_eq!(backup.kind, BridgeKind::TimeAware);
}

#[test]
fn what_the_text_says_of_the_traffic_is_in_it() {
    let net = parse(FULL).unwrap();
    let video = &net.streams[0];
    assert_eq!(
        (video.talker.as_str(), video.listener.as_str()),
        ("camFront.eth", "central.p0")
    );
    assert_eq!(video.bytes_per_frame, Some(Bytes(14000.0)));
    assert_eq!(video.deadline_s, Some(ms(8.0)));
    assert_eq!(video.group.as_deref(), Some("video"));
    let release = Release {
        period_s: Some(ms(10.0)),
        phase_s: us(500.0),
        active_fraction: 0.8,
        pattern: TxPattern::SingleBurst,
        lines_per_frame: 32,
    };
    assert_eq!(video.release, Some(release));
    let packets = Packetization {
        ip_version: IpVersion::Ipv6,
        udp_payload_b: Bytes(1350.0),
        vid: Some(100),
        pcp: 5,
        ..Packetization::default()
    };
    assert_eq!(video.packetization, Some(packets));
    let brake = net.streams[1].release.as_ref().unwrap();
    assert_eq!(
        (brake.pattern, brake.period_s),
        (TxPattern::PerLineBurst, Some(ms(10.0)))
    );
    assert!(net.streams[2].broadcast);
    let camera = &net.mipi_channels[0];
    assert_eq!(
        (
            camera.camera.as_str(),
            camera.ecu.as_str(),
            camera.port.as_str()
        ),
        ("camFront", "central", "csi0")
    );
    assert_eq!(camera.active_fraction, 0.72);
    assert_eq!(camera.rx_fifo_bytes, Some(Bytes(8e6)));
    // 1 MB in 12 ms.
    assert!((camera.lane_rate_bps.0 - 8e6 / 12e-3).abs() < 1.0);
    let detect = &net.pipelines[0];
    let channel = "frontCsi".to_string();
    assert_eq!(detect.trigger, PipelineTrigger::MipiChannel { channel });
    assert_eq!(detect.processing_delay.mean, ms(3.0));
    assert_eq!((detect.max_in_flight, detect.emits.len()), (Some(4), 1));
    let stream = "camVideo".to_string();
    assert_eq!(
        net.pipelines[1].trigger,
        PipelineTrigger::EthStream { stream }
    );
    let service = &net.services[0];
    assert_eq!(
        (service.service_id, service.server.as_str()),
        (101, "safety")
    );
    assert_eq!(
        (service.events.as_slice(), service.ready_time_s),
        (&["brakeCmd".to_string()][..], ms(10.0))
    );
}

/// A network whose switches and timing are given in full. The rule `timing` takes the messages of
/// the clocks, too.
const EXPLICIT: &str = r#"net Explicit {
  duration 200 ms
  gptp domain 3 grandmaster host sync_interval 31.25 ms
  sync_link cable2 master host
  sync_link cable1 master sw
  sensor cam [eth: 1 Gbps vlan 100] { port eth rate 100 Mbps }
  ecu host [eth: 1 Gbps vlan 100]
  switch sw [a b: 1 Gbps vlan 100] {
    kind time_aware
    management_port cpu0
    management 4000
    port a rate 100 Mbps frame_limits '{"rx_untagged": 1518, "rx_tagged": 1522, "tx": 1522}'
    l2_tables '{"vlans": {"100": {"fid": 10, "ports": ["a", "b"]}}, "pvids": {}, "static_entries": [], "flood_unknown_multicast": ["b"]}'
    tcam_entry '{"name": "timing", "offset": 0, "value": [0], "mask": [0], "action": {"forwardVector": {"mode": "add", "outputs": []}}}'
  }
  link cable1 cam.eth <-> sw.a delay 20 ns
  link cable2 sw.b <-> host.eth delay 20 ns
  stream video cam.eth -> host.eth vlan 100 pcp 5 {
    bytes 4000; period 10 ms; deadline 10 ms
    group "video"; group_mac "01:00:5e:00:00:07"; udp_multicast "239.0.0.7" 5000
  }
  req R_VID: stream_deadline video max_loss 0.0
  req R_SYNC: sync_accuracy max_offset 100 us settle 150 ms
}"#;

#[test]
fn forwarding_and_timing_can_be_given_in_full() {
    let net = parse(EXPLICIT).unwrap();
    assert_eq!(net.gptp.profile.domain_number, 3);
    let masters: Vec<_> = (net.gptp.sync_links.iter())
        .map(|l| (l.link.as_str(), l.master.as_str()))
        .collect();
    assert_eq!(masters, [("cable2", "host"), ("cable1", "sw")]);
    let cam = &net.part::<Sensor>("cam").unwrap().station;
    assert_eq!(cam.eth.link_speed_bps, mbps(100.0));
    let sw = bridge(&net, "sw");
    assert_eq!(sw.ports[0].link_speed_bps, mbps(100.0));
    let limits = sw.ports[0].frame_size_limits.unwrap();
    let limits = (limits.rx_untagged, limits.rx_tagged, limits.tx);
    assert_eq!(limits, (1518, 1522, 1522));
    // The port stays when the speed of the controller is given after it.
    let controller = sw.management.as_ref().unwrap();
    assert_eq!(controller.port, "cpu0");
    assert_eq!(controller.ptp_receive.mean, us(250.0));
    assert_eq!(sw.l2.as_ref().unwrap().vlans[&100].ports, ["a", "b"]);
    assert_eq!(sw.tcam[0].name, "timing");
    let video = &net.streams[0];
    assert_eq!(video.group_mac, Some([1, 0, 0x5e, 0, 0, 7]));
    assert_eq!(video.udp_multicast_v4, Some(([239, 0, 0, 7], 5000)));
    assert_eq!(through_sysml(&net), net.to_spec().unwrap());
}

/// Also the messages of the clocks, which the rule takes from both ports: they reach the clock of the
/// switch, which is in step only with them.
#[test]
fn a_network_given_in_full_runs() {
    let verdicts = |text: &str| -> Vec<_> {
        let summary = run(text);
        summary.requirements.iter().map(|r| r.status).collect()
    };
    assert_eq!(verdicts(EXPLICIT), [Verdict::Pass, Verdict::Pass]);
    let no_flood = EXPLICIT.replace(r#"multicast": ["b"]"#, r#"multicast": []"#);
    assert_eq!(verdicts(&no_flood)[0], Verdict::Fail);
}

/// What a stream does not say, the guide does: 1400 B every 10 ms, evenly sent, in VLAN 1.
#[test]
fn a_stream_without_settings_has_those_of_the_guide() {
    let net = "net N {\n  ecu a [eth]\n  ecu b [eth]\n  stream s a.eth -> b.eth\n}";
    let stream = &parse(net).unwrap().streams[0];
    assert_eq!(stream.bytes_per_frame, Some(Bytes(1400.0)));
    let release = stream.release.as_ref().unwrap();
    assert_eq!(release.period_s, Some(ms(10.0)));
    assert_eq!(release.pattern, TxPattern::Paced);
    let packets = stream.packetization.as_ref().unwrap();
    assert_eq!(packets.udp_payload_b, Bytes(1400.0));
    assert_eq!((packets.vid, packets.pcp), (Some(1), 0));
}

/// A camera, a switch and an ECU; `IN_SWITCH` and `IN_CAM` stand where a test adds a line.
const SMALL: &str = "net T {
  duration 0.5 s
  gptp grandmaster host
  sensor cam [eth: 1 Gbps vlan 100] {
    IN_CAM
  }
  ecu host [eth: 1 Gbps vlan 100]
  switch sw [a b: 1 Gbps vlan 100] {
    IN_SWITCH
  }
  link l1 cam.eth <-> sw.a delay 20 ns
  link l2 sw.b <-> host.eth delay 20 ns
  stream video cam.eth -> host.eth vlan 100 pcp 5 { bytes 40000; period 33 ms; deadline 10 ms }
  req R_VID: stream_deadline video max_loss 0.0
}";

fn small(in_cam: &str, in_switch: &str) -> String {
    SMALL
        .replace("IN_CAM", in_cam)
        .replace("IN_SWITCH", in_switch)
}

fn run(text: &str) -> RunSummary {
    LiveSim::new(parse(text).unwrap())
        .unwrap()
        .finish()
        .unwrap()
}

/// The settings decide the run: a rule that drops the frames, or a shaper that is too slow, fails
/// the requirement that is met without them.
#[test]
fn a_rule_and_a_shaper_change_the_run() {
    let plain = run(&small("", ""));
    assert_eq!(plain.requirements[0].status, Verdict::Pass);
    let dropped = run(&small("", "rule noCam [a] vlan 100 pcp 5 -> drop"));
    assert_eq!(dropped.requirements[0].status, Verdict::Fail);
    assert_eq!(dropped.streams[0].frames_delivered, 0);
    let all = run(&small("", "rule none -> drop"));
    assert_eq!(all.streams[0].frames_delivered, 0);
    for other in ["[b] vlan 100", "[a] vlan 101", "pcp 4"] {
        let kept = run(&small("", &format!("rule other {other} -> drop")));
        assert_eq!(kept.requirements[0].status, Verdict::Pass, "{other}");
    }
    let shaped = run(&small("shaper 5 Mbps", ""));
    assert_eq!(shaped.requirements[0].status, Verdict::Fail);
}

#[test]
fn a_slower_controller_is_busier() {
    let busy = |n: &str| {
        let summary = run(&small("", &format!("management {n}")));
        summary.management[0].utilization
    };
    let (slow, fast) = (busy("500"), busy("4000"));
    assert!(slow > 2.0 * fast, "{slow} {fast}");
}

/// A stream that no link carries stands before the others: each still has its own counts.
#[test]
fn a_stream_without_a_route_does_not_mix_up_the_others() {
    let mut net = parse(&small("", "")).unwrap();
    net.add_node("island", Ecu::default());
    let lost = Stream {
        name: "nowhere".into(),
        listener: "island".into(),
        ..net.streams[0].clone()
    };
    let mut fast = Stream {
        name: "fast".into(),
        ..net.streams[0].clone()
    };
    fast.release.as_mut().unwrap().period_s = Some(ms(5.0));
    net.streams.insert(0, lost);
    net.streams.push(fast);
    let mut live = LiveSim::new(net).unwrap();
    live.run_until(0.2).unwrap();
    let released: Vec<_> = (live.model().streams.iter())
        .map(|s| (s.name.as_str(), s.live.released))
        .collect();
    assert_eq!(released, [("nowhere", 0), ("video", 7), ("fast", 40)]);
}

#[test]
fn what_the_language_does_not_have_is_an_error_with_its_line() {
    let in_switch = [
        (
            "forwarding cut_trough",
            "unknown forwarding `cut_trough`; there is store_and_forward, cut_through",
        ),
        ("kind transparnt", "unknown kind `transparnt`"),
        ("loop_protection stpp", "unknown loop_protection `stpp`"),
        ("management -5", "must be above 0, not -5"),
        ("management 5 6", "`6` has no meaning here"),
        (
            "flood_everything yes",
            "unknown node directive `flood_everything`",
        ),
        ("shaper 5 Mbps", "a switch has no `shaper`"),
        ("rule r [x] -> drop", "the switch has no port `x`"),
        ("rule r -> teleport", "unknown rule action `teleport`"),
        (
            "rule r -> redirect",
            "expected target port after `redirect` at its end",
        ),
        ("rule r -> redirect z", "the switch has no port `z`"),
        ("rule r -> requeue 8", "a queue is from 0 to 7, not `8`"),
        (
            "rule r vlan 5000 -> drop",
            "a VLAN is from 1 to 4094, not `5000`",
        ),
        ("rule r drop", "expected `->`"),
        ("rule r -> drop; rule r -> drop", "two rules `r`"),
        (
            r#"rule r -> drop; tcam_entry '{"name": "r", "offset": 0, "value": [], "mask": [], "action": "drop"}'"#,
            "two rules `r`",
        ),
        ("tcam_entry '{}'", "tcam_entry: missing field `name`"),
        (
            r#"l2_tables '{"vlans": {}, "pvids": {}, "static_entries": [], "flood_brodcast": []}'"#,
            "l2_tables: unknown field `flood_brodcast`",
        ),
        ("l2_tables '{", "a `'` is never closed"),
        (
            r#"port a frame_limits '{"rx": 1}'"#,
            "frame_limits: unknown field `rx`",
        ),
        ("management_port", "expected the name of the internal port"),
    ];
    for (line, expected) in in_switch {
        fails(&small("", line), 9, expected);
    }
    let in_cam = [
        (
            "drfit_ppm 5",
            "unknown node directive `drfit_ppm`; there is drift_ppm",
        ),
        ("drift_ppm fast", "invalid number `fast`"),
        ("queue_capacity", "expected queue_capacity at its end"),
        (
            "start_offset 5 [min]",
            "expected a unit (s, ms, us, µs, ns), found `min`",
        ),
        ("start_offset 5 min", "`min` has no meaning here"),
        ("port p9 vlan 5", "the node has no port `p9`"),
        ("port eth mac \"02:00\"", "`02:00` is not a MAC address"),
        ("port eth ip \"10.0\"", "`10.0` is not an IP address"),
        (
            "forwarding cut_through",
            "unknown node directive `forwarding`",
        ),
        (
            "allow \"l2_lop:why\"",
            "`l2_lop` is not a configuration check (shared_port",
        ),
        ("allow \"l2_loop\"", "`l2_loop` is allowed without a reason"),
        ("allow \"open", "a `\"` is never closed"),
        ("drift_ppm 5 { x 1 }", "no `{ }` belongs here"),
    ];
    for (line, expected) in in_cam {
        fails(&small(line, ""), 5, expected);
    }
}

fn fails(text: &str, line: usize, expected: &str) {
    let e = parse(text).expect_err(expected);
    assert!(
        e.starts_with(&format!("line {line}: ")) && e.contains(expected),
        "{expected}\n{e}"
    );
}

#[test]
fn a_wrong_statement_is_an_error_with_its_line() {
    let wrong = [
        ("bogus 1", "unknown network keyword `bogus`"),
        ("duration nope", "invalid number `nope`"),
        ("duration :", "expected duration, found `:`"),
        ("trace other", "unknown trace level `other`"),
        ("gptp grandmaster nobody", "there is no node `nobody`"),
        (
            "gptp sync_interval 100 ms",
            "sync_interval is a power of two",
        ),
        ("gptp sync_interval 0", "sync_interval is a power of two"),
        ("gptp sync_interval -1 s", "sync_interval is a power of two"),
        ("gptp domain 128", "a domain is from 0 to 127, not `128`"),
        ("sync_link", "expected the name of a link"),
        ("sync_link l1 sw", "expected `master`"),
        ("sync_link l1 master nobody", "there is no node `nobody`"),
        ("sync_domain", "expected sync_domain name"),
        ("sensor", "expected node name"),
        ("sensor 9s", "expected node name, found `9s`"),
        ("sensor s-1", "expected node name, found `s-1`"),
        ("sensor s [eth", "expected a port name"),
        ("sensor s [eth: 0 Gbps]", "speed must be above 0, not 0"),
        ("sensor s []", "`[ ]` names no port"),
        ("sensor s [a a]", "two ports `a`"),
        ("ecu cam", "`cam` is already the name in line 4"),
        (
            "link l cam.eth host.eth",
            "expected `<->`, found `host.eth`",
        ),
        ("link l cam <-> host.eth", "expected `node.port`"),
        (
            "link l cam. <-> host.eth",
            "expected `node.port`, got `cam.`",
        ),
        (
            "link l .eth <-> host.eth",
            "expected `node.port`, got `.eth`",
        ),
        (
            "link l cam.eth <-> host.p7",
            "`host` has no port `p7`; it has eth",
        ),
        ("stream s cam.eth host.eth", "expected `->`"),
        (
            "stream s cam.eth -> host.eth { wat 1 }",
            "unknown stream directive `wat`",
        ),
        (
            "stream s cam.eth -> host.eth { period 0 }",
            "period must be above 0",
        ),
        (
            "stream s cam.eth -> host.eth { active_fraction 2 }",
            "is from 0 to 1, not 2",
        ),
        ("stream s cam.eth -> host.eth prio 3", "unknown word `prio`"),
        (
            "req R1 unknown_kind",
            "unknown requirement kind `unknown_kind`",
        ),
        ("req R1 stream_deadline", "expected stream name"),
        (
            "req R1 stream_deadline nothing",
            "there is no stream `nothing`",
        ),
        (
            "req R1 sync_accuracy domain nothing",
            "there is no sync_domain `nothing`",
        ),
        ("mipi m to host.csi0", "needs `from` a camera"),
        ("mipi m from cam", "needs `to ecu.input`"),
        (
            "mipi m from cam to host.c fps 30 transfer 50 ms",
            "transfer must fit in a frame's time",
        ),
        (
            "mipi m from cam to host.c fps 30 transfer 0 ms",
            "transfer must fit in a frame's time",
        ),
        ("pipeline p on host", "needs `in` an input"),
        (
            "pipeline p on host in video, video",
            "one input starts a pipeline",
        ),
        (
            "pipeline p on host in nothing",
            "there is no stream or mipi channel `nothing`",
        ),
        (
            "pipeline p on host in video emit nothing",
            "there is no stream `nothing`",
        ),
        ("service s", "needs a `provider`"),
        ("service s provider host", "no stream from `host`"),
        (
            "service s provider cam subs sw",
            "no stream goes from `cam` to it",
        ),
        (
            "service s provider cam find_at 1 s",
            "unknown word `find_at`",
        ),
        ("}", "`}` closes nothing"),
    ];
    for (statement, expected) in wrong {
        let text = small("", "").replace("  req R_VID", &format!("  {statement}\n  req R_VID"));
        let line = if statement == "}" { 16 } else { 14 };
        fails(&text, line, expected);
    }
    let whole = [
        ("net", "line 1: expected network name"),
        ("net X", "line 1: expected `{`"),
        ("ecu x", "line 1: expected `net Name {`"),
        ("net X {\n ecu e [eth]", "line 1: this `{` is never closed"),
        ("net X\n{", "line 2: `{` belongs on the line that it opens"),
        (
            "net X {\n}\necu e",
            "line 3: nothing may follow the network's `}`",
        ),
        ("// nothing", "empty network definition"),
    ];
    for (text, expected) in whole {
        let e = parse(text).expect_err(expected);
        assert!(e.starts_with(expected), "{expected}\n{e}");
    }
}

/// The verdicts of a run that goes on: undecided until something is measured, never against a
/// frame that is still in time, and at the end those of the summary.
#[test]
fn the_verdicts_on_the_way_become_the_verdicts_of_the_end() {
    let text = small("", "").replace(
        "  req R_VID",
        "  req R_SYNC: sync_accuracy max_offset 1 us settle 400 ms\n  req R_VID",
    );
    let mut live = LiveSim::new(parse(&text).unwrap()).unwrap();
    let statuses = |live: &LiveSim| live.verdicts().iter().map(|v| v.status).collect::<Vec<_>>();
    assert_eq!(statuses(&live), [Verdict::Unknown; 2]);
    // Whatever is on its way at the moment is not lost.
    for ms in 1..400 {
        live.run_until(f64::from(ms) * 1e-3).unwrap();
        assert!(!statuses(&live).contains(&Verdict::Fail), "{ms} ms");
    }
    live.run_until(0.5).unwrap();
    let now = live.verdicts();
    let end = live.finish().unwrap().requirements;
    let json = |v: &[_]| serde_json::to_string(v).unwrap();
    assert_eq!(json(&now), json(&end));
    assert_eq!(statuses(&live), [Verdict::Pass; 2]);
}

/// The network of the guide is one that runs and meets its requirements.
#[test]
fn the_network_of_the_guide_meets_its_requirements() {
    let guide = include_str!("../../../docs/MSYSML.md");
    let (_, after) = guide.split_once("```\nnet ").unwrap();
    let (net, _) = after.split_once("```").unwrap();
    let summary = run(&format!("net {net}"));
    assert_eq!(summary.status, Verdict::Pass, "{:#?}", summary.requirements);
}

/// A check of the text gives what must be changed, and not what the text allows or a mere note.
#[test]
fn a_check_gives_what_the_text_does_not_allow() {
    // 10.2 Mbit/s on average.
    let slow = |allowed: &str| {
        small("", "")
            .replace("cam [eth: 1 Gbps", "cam [eth: 5 Mbps")
            .replace("sw.a delay 20 ns", &format!("sw.a delay 20 ns {allowed}"))
    };
    let found = |text: &str| {
        let (net, found) = check(text).unwrap();
        assert_eq!(net.streams[0].name, "video");
        let of = |f: Finding| (f.check, f.severity);
        found.into_iter().map(of).collect::<Vec<_>>()
    };
    let overload = ("link_overload".to_string(), Severity::Error);
    assert_eq!(found(&slow("")), [overload]);
    assert_eq!(found(&slow("allow \"link_overload:a test\"")), []);
    // Two streams that meet are worth a note, and no more.
    let two = small("", "").replace("[a b:", "[a b c:").replace(
        "  req R_VID",
        "  sensor cam2 [eth: 1 Gbps vlan 100]
  link l3 cam2.eth <-> sw.c
  stream more cam2.eth -> host.eth vlan 100 pcp 5
  req R_VID",
    );
    let (all, _) = check_all(&parse(&two).unwrap().to_spec().unwrap());
    let notes: Vec<_> = all.iter().map(|f| f.severity).collect();
    assert_eq!(notes, [Severity::Info]);
    assert_eq!(found(&two), []);
}

#[test]
fn the_address_of_a_group_is_checked() {
    let wrong = [
        (
            "group_mac \"02:00:00:00:00:01\"",
            "`02:00:00:00:00:01` is not the MAC address of a group",
        ),
        (
            "group_mac \"ff:ff:ff:ff:ff:ff\"",
            "is not the MAC address of a group",
        ),
        (
            "udp_multicast \"10.0.0.1\" 5000",
            "`10.0.0.1` is not an IPv4 multicast address",
        ),
        (
            "udp_multicast \"239.0.0.7\" 0",
            "a UDP port is from 1 to 65535",
        ),
    ];
    for (line, expected) in wrong {
        let text = small("", "").replace("bytes 40000", line);
        let at = text.lines().position(|l| l.contains(line)).unwrap() + 1;
        fails(&text, at, expected);
    }
}
