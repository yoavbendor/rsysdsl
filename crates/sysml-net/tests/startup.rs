//! Nodes, switches and links that come up late or go away: `net::PowerSupply` and the cable times
//! of `net::Link`.

use sysml_net::elaborate::{elaborate_units, ElaborateOptions};
use sysml_net::net::reference::{baseline8, EcuPart};
use sysml_net::net::*;
use sysml_net::observe::{EventKind, Observer};
use sysml_net::sim::{simulate, LiveSim, NodeStartSummary, RunSummary, StreamSummary};
use sysml_net::spec::TraceLevel;

/// `gm`, `cam` and `ecu` on switch `sw`. The camera sends the ECU a frame every 10 ms, the ECU
/// answers the camera every 20 ms.
fn lab() -> Network {
    let mut net = Network::new("lab");
    net.add_node("sw", Bridge::with_ports(3));
    for (node, port) in [("gm", "p1"), ("cam", "p2"), ("ecu", "p3")] {
        net.add_node(node, EcuPart::default());
        net.connect(&format!("l_{node}"), (node, "eth"), ("sw", port));
        net.clock_mut(node).unwrap().drift_ppm = Some(if node == "gm" { 3.0 } else { -20.0 });
    }
    for (name, from, to, period) in [("video", "cam", "ecu", 10.0), ("reply", "ecu", "cam", 20.0)] {
        let s = net.stream(name, from, to);
        s.bytes_per_frame = Some(Bytes(4000.0));
        s.release = Some(Release {
            period_s: Some(ms(period)),
            ..Release::default()
        });
    }
    net.gptp.grandmaster = Some("gm".into());
    net.gptp.profile.log_sync_interval = -5;
    net.sim.duration_s = Seconds(3.0);
    net.sim.warmup_s = Seconds(0.0);
    net.sim.trace_level = TraceLevel::Full;
    net
}

fn run(net: &Network) -> (RunSummary, Observer) {
    simulate(net.to_spec().unwrap()).unwrap()
}

fn stream<'a>(s: &'a RunSummary, name: &str) -> &'a StreamSummary {
    s.streams.iter().find(|x| x.name == name).unwrap()
}

fn node<'a>(s: &'a RunSummary, name: &str) -> &'a NodeStartSummary {
    let nodes = &s.startup.as_ref().expect("a start-up").nodes;
    nodes.iter().find(|n| n.node == name).unwrap()
}

fn first_frame(s: &RunSummary, listener: &str) -> f64 {
    node(s, listener).first_frames[0].at_s.expect("a frame")
}

/// When the state changed during the run (to the nearest microsecond), and to what.
fn changes(obs: &Observer, path: &str) -> Vec<(f64, f64)> {
    let h = obs
        .history(path)
        .unwrap_or_else(|| panic!("no state {path}"));
    let us = |t: u64| (t as f64 * 1e-3).round() / 1e6;
    h.iter().skip(1).map(|&(t, v)| (us(t), v)).collect()
}

fn dropped(obs: &Observer, why: &str) -> usize {
    let events = obs.events.iter();
    events
        .filter(|e| e.kind == EventKind::Drop && e.note == why)
        .count()
}

fn near(a: f64, b: f64, by: f64) {
    assert!((a - b).abs() <= by, "{a} is not within {by} of {b}");
}

// ---- nothing late ----

#[test]
fn a_network_that_is_there_from_the_start_says_nothing_about_it() {
    let spec = lab().to_spec().unwrap();
    let text = serde_json::to_string(&spec).unwrap();
    assert!(!text.contains("power") && !text.contains("cable"), "{text}");
    let (s, obs) = simulate(spec).unwrap();
    assert!(s.startup.is_none());
    let states = obs.paths();
    assert!(!states
        .iter()
        .any(|p| p.contains("powerState") || p.contains("linkState")));
    assert_eq!(s.streams[0].frames_lost, 0);
}

// ---- a late node ----

#[test]
fn an_ecu_that_powers_up_late_gets_its_data_once_it_has_booted() {
    let mut net = lab();
    *net.power_mut("ecu").unwrap() = PowerSupply::late(ms(500.0), ms(300.0));
    let (s, obs) = run(&net);

    let states = changes(&obs, "lab.ecu.power.powerState");
    assert_eq!(states, [(0.5, 1.0), (0.8, 2.0)], "starting, then running");
    let link = changes(&obs, "lab.l_ecu.linkState");
    assert_eq!(
        link.last(),
        Some(&(0.5, 2.0)),
        "up as soon as both have power"
    );

    let ecu = node(&s, "ecu");
    assert_eq!((ecu.power_on_s, ecu.running_s), (Some(0.5), Some(0.8)));
    // The next frame of the camera after 0.8 s: they come every 10 ms.
    let first = first_frame(&s, "ecu");
    assert!((0.8..0.82).contains(&first), "{first}");
    // Its clock follows only after that.
    let locked = ecu.clock_locked_s.unwrap();
    assert!(locked > 0.8 && locked < 1.5, "{locked}");

    // 0.8 s of the camera's frames went nowhere; the ECU itself released none meanwhile.
    let video = stream(&s, "video");
    near(video.frames_lost as f64, 80.0, 2.0);
    assert_eq!(
        video.frames_released,
        video.frames_delivered + video.frames_lost + video.in_flight_at_end
    );
    let reply = stream(&s, "reply");
    near(reply.frames_released as f64, 110.0, 2.0);
    assert_eq!(reply.frames_lost, 0);
    // First nobody is there, then somebody who does not listen yet.
    assert!(dropped(&obs, "link down") > 0);
    assert!(dropped(&obs, "node not running") > 0);
    let warned = |s: &RunSummary| {
        s.warnings
            .iter()
            .any(|w| w.contains("lab.video: its first"))
    };
    assert!(warned(&s), "{:?}", s.warnings);

    // Counted from when the network is up, nothing is lost.
    net.sim.warmup_s = Seconds(1.0);
    let (s, _) = run(&net);
    assert_eq!(stream(&s, "video").frames_lost, 0);
    assert!(!warned(&s), "{:?}", s.warnings);
}

#[test]
fn a_node_that_never_gets_power_never_answers() {
    let mut net = lab();
    net.power_mut("ecu").unwrap().on_at_s = Seconds(100.0);
    let (s, obs) = run(&net);
    let ecu = node(&s, "ecu");
    assert_eq!((ecu.power_on_s, ecu.running_s), (None, None));
    assert_eq!(ecu.first_frames[0].at_s, None);
    assert_eq!(stream(&s, "reply").frames_released, 0);
    assert_eq!(stream(&s, "video").frames_delivered, 0);
    let clock = s.clocks.iter().find(|c| c.node == "ecu").unwrap();
    assert_eq!(
        (clock.syncs_received, clock.servo_state.as_str()),
        (0, "unlocked")
    );
    assert!(changes(&obs, "lab.ecu.clock.syncCount").is_empty());
}

#[test]
fn the_accuracy_of_a_late_clock_counts_from_when_it_runs() {
    let accuracy = |settle: f64| {
        let mut net = lab();
        *net.power_mut("ecu").unwrap() = PowerSupply::late(Seconds(1.0), ms(200.0));
        let kind = RequirementKind::SyncAccuracy {
            max_offset_s: us(1.0),
            settle_time_s: Seconds(settle),
        };
        net.satisfy("accurate", "gptp", kind);
        run(&net).0.requirements[0].status
    };
    // 0.9 s after t = 0 it has no power; 0.9 s after 1.2 s it is locked.
    assert_eq!(accuracy(0.9), sysml_ir::Verdict::Pass);
    assert_eq!(accuracy(0.0), sysml_ir::Verdict::Fail);
}

#[test]
fn a_late_grandmaster_leaves_the_clocks_alone_until_it_is_there() {
    let mut net = lab();
    *net.power_mut("gm").unwrap() = PowerSupply::late(Seconds(1.0), Seconds(0.0));
    let (s, obs) = run(&net);
    let states = changes(&obs, "lab.cam.clock.servo.servoState");
    assert!(states[0].0 > 1.0, "{states:?}");
    assert_eq!(states.last().unwrap().1, 2.0, "locked");
    assert!(node(&s, "cam").clock_locked_s.unwrap() > 1.0);
}

// ---- power that fails ----

#[test]
fn a_power_failure_loses_what_was_there_and_the_clock_locks_again() {
    let mut net = lab();
    let p = net.power_mut("ecu").unwrap();
    p.boot_time_s = ms(100.0);
    p.off_at_s = Some(Seconds(1.0));
    p.on_again_at_s = Some(Seconds(1.5));
    let (s, obs) = run(&net);
    let states = changes(&obs, "lab.ecu.power.powerState");
    assert_eq!(states, [(0.1, 2.0), (1.0, 0.0), (1.5, 1.0), (1.6, 2.0)]);
    let servo = changes(&obs, "lab.ecu.clock.servo.servoState");
    let after = |t: f64| servo.iter().find(|(x, _)| *x >= t).unwrap();
    assert_eq!(*after(1.0), (1.0, 0.0), "unlocked at once");
    assert!(after(1.1).0 > 1.6);
    assert_eq!(servo.last().unwrap().1, 2.0);
    // The last start is the one that is reported.
    let ecu = node(&s, "ecu");
    assert_eq!((ecu.power_on_s, ecu.running_s), (Some(1.5), Some(1.6)));
    assert!(ecu.clock_locked_s.unwrap() > 1.6 && first_frame(&s, "ecu") > 1.6);
    // 0.1 s at the start and 0.6 s in the middle.
    near(stream(&s, "video").frames_lost as f64, 70.0, 3.0);
    // The queues it left are empty, and nothing counts as still on its way for ever.
    assert!(stream(&s, "video").in_flight_at_end <= 1);
}

#[test]
fn a_node_that_loses_power_while_it_boots_starts_from_the_beginning() {
    let mut net = lab();
    let p = net.power_mut("ecu").unwrap();
    *p = PowerSupply::late(ms(500.0), ms(300.0));
    p.off_at_s = Some(ms(600.0));
    p.on_again_at_s = Some(ms(700.0));
    let (s, obs) = run(&net);
    let states = changes(&obs, "lab.ecu.power.powerState");
    // Not at 0.8 s, when the first boot would have been done.
    assert_eq!(states, [(0.5, 1.0), (0.6, 0.0), (0.7, 1.0), (1.0, 2.0)]);
    assert_eq!(node(&s, "ecu").running_s, Some(1.0));
}

#[test]
fn a_restart_forgets_the_first_frames_of_that_node_only() {
    let mut net = lab();
    let s = net.stream("status", "gm", "cam");
    s.release = Some(Release {
        period_s: Some(ms(10.0)),
        ..Release::default()
    });
    s.bytes_per_frame = Some(Bytes(100.0));
    let p = net.power_mut("ecu").unwrap();
    p.off_at_s = Some(Seconds(1.0));
    p.on_again_at_s = Some(Seconds(2.0));
    let (s, _) = run(&net);
    let first = |listener: &str, name: &str| {
        let frames = &node(&s, listener).first_frames;
        let f = frames.iter().find(|f| f.stream == name);
        f.unwrap_or_else(|| panic!("no {name} at {listener}"))
            .at_s
            .unwrap()
    };
    // It listens to one and talks on the other.
    assert!((2.0..2.03).contains(&first("ecu", "video")));
    assert!((2.0..2.03).contains(&first("cam", "reply")));
    assert!(first("cam", "status") < 0.02);
    // A node lists what it listens to, and nothing else.
    assert!(node(&s, "gm").first_frames.is_empty());
    assert_eq!(node(&s, "ecu").first_frames.len(), 1);
}

#[test]
fn losses_are_put_down_to_the_start_only_when_they_come_from_it() {
    let warned = |s: &RunSummary, stream: &str| {
        let start = format!("lab.{stream}: ");
        s.warnings
            .iter()
            .any(|w| w.starts_with(&start) && w.contains("come up"))
    };
    // A stream whose talker never ran has lost nothing.
    let mut net = lab();
    net.power_mut("ecu").unwrap().on_at_s = Seconds(100.0);
    let (s, _) = run(&net);
    assert!(
        warned(&s, "video") && !warned(&s, "reply"),
        "{:?}",
        s.warnings
    );

    // The first frame arrives in the moment the statistics start, and a later one is lost.
    let mut net = lab();
    net.power_mut("ecu").unwrap().on_at_s = ms(500.0);
    net.link_mut("l_ecu").unwrap().disconnected_at_s = Some(Seconds(2.0));
    let (s, _) = run(&net);
    let first = first_frame(&s, "ecu");
    for (warmup, late) in [(first, false), (first - 1e-9, true)] {
        net.sim.warmup_s = Seconds(warmup);
        let (s, _) = run(&net);
        assert!(stream(&s, "video").frames_lost > 0);
        assert_eq!(warned(&s, "video"), late, "{:?}", s.warnings);
    }
}

// ---- links ----

#[test]
fn a_cable_that_is_plugged_in_late_and_comes_loose() {
    let mut net = lab();
    let l = net.link_mut("l_ecu").unwrap();
    l.connected_at_s = ms(500.0);
    l.link_up_time_s = ms(100.0);
    l.disconnected_at_s = Some(Seconds(1.0));
    l.reconnected_at_s = Some(Seconds(2.0));
    let (s, obs) = run(&net);
    let (down, training, up) = (0.0, 1.0, 2.0);
    let states = changes(&obs, "lab.l_ecu.linkState");
    let wanted = [
        (0.5, training),
        (0.6, up),
        (1.0, down),
        (2.0, training),
        (2.1, up),
    ];
    assert_eq!(states, wanted);
    // The ECU runs all the time: what it sends into the link is lost.
    assert!(obs.paths().iter().all(|p| !p.contains("powerState")));
    let reply = stream(&s, "reply");
    near(reply.frames_released as f64, 150.0, 1.0);
    near(reply.frames_lost as f64, (0.6 + 1.1) / 0.02, 3.0);
    let startup = s.startup.as_ref().unwrap();
    assert_eq!(startup.links[0].up_s, Some(2.1));
    // Without Syncs its clock runs on alone, and it finds them again.
    let servo = changes(&obs, "lab.ecu.clock.servo.servoState");
    assert!(servo.iter().any(|&(t, v)| v == 3.0 && t > 1.0 && t < 2.0));
    assert_eq!(servo.last().unwrap().1, 2.0);
}

#[test]
fn a_frame_on_the_wire_when_the_link_goes_down_is_lost() {
    let mut net = lab();
    let l = net.link_mut("l_ecu").unwrap();
    // As long as a second of light: every frame is on the wire for 20 ms.
    l.propagation_delay_s = ms(20.0);
    // Between two releases, so that none of them finds it down.
    l.disconnected_at_s = Some(Seconds(1.004));
    l.reconnected_at_s = Some(Seconds(1.006));
    let (s, _) = run(&net);
    // Up again before they would have arrived, and still they do not.
    assert_eq!(stream(&s, "video").frames_lost, 2);
}

#[test]
fn a_cable_that_comes_loose_again_during_its_training_starts_from_the_beginning() {
    let mut net = lab();
    let l = net.link_mut("l_ecu").unwrap();
    l.link_up_time_s = ms(100.0);
    l.connected_at_s = ms(500.0);
    l.disconnected_at_s = Some(ms(550.0));
    l.reconnected_at_s = Some(ms(580.0));
    let (_, obs) = run(&net);
    let states = changes(&obs, "lab.l_ecu.linkState");
    // Not at 0.6 s, when the first training would have been done.
    assert_eq!(states, [(0.5, 1.0), (0.55, 0.0), (0.58, 1.0), (0.68, 2.0)]);
}

#[test]
fn the_switch_may_be_the_first_end_of_a_link() {
    let mut net = lab();
    let l = net.link_mut("l_cam").unwrap();
    std::mem::swap(&mut l.a, &mut l.b);
    l.disconnected_at_s = Some(Seconds(1.0));
    let (_, obs) = run(&net);
    assert_eq!(
        changes(&obs, "lab.l_cam.linkState").last(),
        Some(&(1.0, 0.0))
    );
}

#[test]
fn what_waits_for_a_link_that_goes_down_is_lost() {
    let mut net = lab();
    // 8 of the 10 Mbit/s: most of the time something waits in the switch.
    for (node, port) in [("ecu", "eth"), ("sw", "p3")] {
        net.port_mut(node, port).unwrap().link_speed_bps = mbps(10.0);
    }
    net.stream_mut("video").unwrap().bytes_per_frame = Some(Bytes(9000.0));
    net.link_mut("l_ecu").unwrap().disconnected_at_s = Some(Seconds(1.002));
    let (s, obs) = run(&net);
    for what in ["occupancy", "frames"] {
        let path = format!("lab.sw.egress[p3].queues[0].{what}");
        let h = obs.history(&path).unwrap();
        let before = h.iter().rev().find(|(t, _)| *t < 1_002_000_000);
        assert!(before.unwrap().1 > 0.0, "{path} was not used");
        let &(t, v) = h.last().unwrap();
        assert_eq!((t, v), (1_002_000_000, 0.0), "{path}");
    }
    // No frame is sent into the link after that, and the ones that waited count as lost.
    let sent = obs
        .events
        .iter()
        .filter(|e| e.kind == EventKind::Transmit && e.at == "lab.sw.p3" && e.t > 1_002_000_000);
    assert_eq!(sent.count(), 0);
    assert!(dropped(&obs, "link down") > 0);
    let video = stream(&s, "video");
    assert_eq!(
        video.frames_delivered + video.frames_lost,
        video.frames_released
    );
}

// ---- switches ----

#[test]
fn a_late_switch_holds_everything_behind_it_back() {
    let mut net = lab();
    *net.power_mut("sw").unwrap() = PowerSupply::late(ms(400.0), ms(100.0));
    let (s, _) = run(&net);
    assert!((0.5..0.52).contains(&first_frame(&s, "ecu")));
    assert!((0.5..0.53).contains(&first_frame(&s, "cam")));
    assert_eq!(s.startup.as_ref().unwrap().links.len(), 3);
    // Every node is listed: what was on all the time as well.
    assert_eq!(node(&s, "ecu").running_s, Some(0.0));
}

#[test]
fn the_controller_of_a_late_switch_boots_after_the_switch() {
    let mut net = lab();
    let sw: &mut Bridge = net.part_mut("sw").unwrap();
    sw.power = PowerSupply::late(ms(400.0), ms(100.0));
    sw.management = Some(SwitchManagement {
        boot_time_s: ms(250.0),
        ..SwitchManagement::default()
    });
    let (s, obs) = run(&net);
    assert_eq!(node(&s, "sw").running_s, Some(0.75));
    let first = first_frame(&s, "ecu");
    assert!((0.75..0.77).contains(&first), "{first}");
    assert!(dropped(&obs, "switch resetting") > 0);
    // A power failure stops the controller, too.
    net.power_mut("sw").unwrap().off_at_s = Some(Seconds(2.0));
    let (s, _) = run(&net);
    assert_eq!(node(&s, "sw").running_s, None);
    let video = stream(&s, "video");
    near(video.frames_delivered as f64, 125.0, 3.0);
}

#[test]
fn a_cold_start_is_reported_as_a_start() {
    let mut net = lab();
    let sw: &mut Bridge = net.part_mut("sw").unwrap();
    sw.management = Some(SwitchManagement {
        cold_start: true,
        boot_resets_switch: true,
        ..SwitchManagement::default()
    });
    let (s, _) = run(&net);
    assert_eq!(node(&s, "sw").running_s, Some(0.2));
    assert!(first_frame(&s, "ecu") > 0.2);
}

#[test]
fn a_switch_forgets_who_was_behind_a_link_that_went_down() {
    let mut net = lab();
    let sw: &mut Bridge = net.part_mut("sw").unwrap();
    let ports: Vec<String> = ["p1", "p2", "p3"].map(String::from).into();
    let vlan = VlanDomain {
        fid: 1,
        ports: ports.clone(),
    };
    sw.l2 = Some(L2Forwarding {
        vlans: [(1, vlan)].into(),
        pvids: ports.iter().map(|p| (p.clone(), 1)).collect(),
        learning: Some(MacLearning {
            capacity: 16,
            age_ns: u64::MAX,
            prevent_moves: false,
        }),
        ..L2Forwarding::default()
    });
    net.stream_mut("reply")
        .unwrap()
        .release
        .as_mut()
        .unwrap()
        .phase_s = Seconds(2.5);
    let lost = |net: &Network| stream(&run(net).0, "video").frames_lost;
    // Nobody has heard the ECU before its first reply, and unknown addresses are not flooded.
    let before_reply = lost(&net);
    net.link_mut("l_ecu").unwrap().disconnected_at_s = Some(Seconds(2.7));
    net.link_mut("l_ecu").unwrap().reconnected_at_s = Some(Seconds(2.71));
    assert!(lost(&net) > before_reply, "{before_reply}");
}

// ---- the model ----

#[test]
fn times_that_make_no_sense_are_refused() {
    let refused = |change: fn(&mut Network)| {
        let mut net = lab();
        change(&mut net);
        simulate(net.to_spec().unwrap()).err().unwrap()
    };
    let e = refused(|n| n.power_mut("ecu").unwrap().on_again_at_s = Some(Seconds(1.0)));
    assert!(e.contains("lab.ecu.power: it comes back"), "{e}");
    let e = refused(|n| {
        let p = n.power_mut("ecu").unwrap();
        (p.on_at_s, p.off_at_s) = (Seconds(1.0), Some(Seconds(0.5)));
    });
    assert!(e.contains("not one after the other"), "{e}");
    let e = refused(|n| n.link_mut("l_ecu").unwrap().link_up_time_s = Seconds(-1.0));
    assert!(e.contains("lab.l_ecu: a time is negative"), "{e}");
}

#[test]
fn sysml_text_says_when_a_node_and_a_link_come_up() {
    let mut net = lab();
    *net.power_mut("ecu").unwrap() = PowerSupply::late(ms(500.0), ms(300.0));
    net.link_mut("l_cam").unwrap().link_up_time_s = ms(50.0);
    let text = net.to_sysml().unwrap();
    let units = [
        ("SysmlStdNet.sysml".into(), sysml_net::STD_NET_SYSML.into()),
        ("written.sysml".into(), text.clone()),
    ];
    let read = elaborate_units(&units, &ElaborateOptions::default()).unwrap();
    let wrote = net.to_spec().unwrap();
    assert_eq!(
        (wrote.nodes, wrote.links),
        (read.nodes, read.links),
        "{text}"
    );
}

#[test]
fn a_run_cannot_change_the_power_that_the_model_plans() {
    let mut net = lab();
    net.power_mut("ecu").unwrap().on_at_s = Seconds(1.0);
    let mut live = LiveSim::new(net).unwrap();
    live.run_until(0.5).unwrap();
    let earlier = live.edit(|n| {
        n.power_mut("ecu")?.on_at_s = Seconds(0.7);
        Ok(())
    });
    let e = earlier.unwrap_err();
    assert!(e.contains("node `ecu` cannot change during a run"), "{e}");
}

#[test]
fn the_reference_network_with_every_ecu_late() {
    let mut net = baseline8();
    net.sim.duration_s = Seconds(1.0);
    net.sim.warmup_s = ms(600.0);
    for ecu in ["ecu1", "ecu2"] {
        *net.power_mut(ecu).unwrap() = PowerSupply::late(ms(200.0), ms(100.0));
    }
    let (s, _) = run(&net);
    for x in &s.streams {
        assert_eq!(x.frames_lost, 0, "{}: {:?}", x.name, s.warnings);
        assert!(x.frames_delivered > 0, "{}", x.name);
    }
}
