//! A switch's management controller (`net::SwitchManagement`): one CPU behind an internal port
//! does the gPTP of every port and domain, writes the tables, and updates itself.

use sysml_net::check::{check_all, Severity};
use sysml_net::control::{
    ApplyMode, ControlCommand, ControlRequest, ControlSession, PatchKind, PatchOp,
};
use sysml_net::elaborate::{elaborate_units, ElaborateOptions};
use sysml_net::net::codegen::rust_source;
use sysml_net::net::reference::{baseline8, EcuPart};
use sysml_net::net::*;
use sysml_net::observe::Observer;
use sysml_net::sim::{management_loads, simulate, LiveSim, ManagementSummary, RunSummary};
use sysml_net::spec::{NetSpec, TraceLevel};
use sysml_net::view::{self, LiveView, VManagement};

#[path = "generated/managed_switch_import.rs"]
mod generated;

fn fixed(mean: f64) -> Dist {
    Dist {
        mean: Seconds(mean),
        ..Dist::default()
    }
}

/// `n` stations `e1..` on switch `sw`, `e1` the grandmaster. Sync 8 times a second and Pdelay
/// once a second, the profile's defaults.
fn star(n: usize, management: Option<SwitchManagement>) -> Network {
    let mut net = Network::new("lab");
    let bridge = Bridge {
        management,
        ..Bridge::with_ports(n)
    };
    net.add_node("sw", bridge);
    for i in 1..=n {
        let name = format!("e{i}");
        net.add_node(&name, EcuPart::default());
        let port = format!("p{i}");
        net.connect(&name, (&name, "eth"), ("sw", &port))
            .propagation_delay_s = ns(50.0);
        // Clocks that part quickly when they are left alone.
        let sign = if i % 2 == 0 { 1.0 } else { -1.0 };
        net.clock_mut(&name).unwrap().drift_ppm = Some(sign * 10.0 * i as f64);
    }
    net.gptp.grandmaster = Some("e1".into());
    net.gptp.profile.log_sync_interval = -3;
    net.gptp.profile.log_pdelay_req_interval = 0;
    net.sim.duration_s = Seconds(6.0);
    net.sim.warmup_s = Seconds(2.0);
    net.sim.trace_level = TraceLevel::Events;
    net
}

fn management(net: &mut Network) -> &mut SwitchManagement {
    let b: &mut Bridge = net.part_mut("sw").unwrap();
    b.management.as_mut().unwrap()
}

fn run(net: &Network) -> (RunSummary, Observer) {
    simulate(net.to_spec().unwrap()).unwrap()
}

fn mcu(s: &RunSummary) -> &ManagementSummary {
    assert_eq!(s.management.len(), 1);
    &s.management[0]
}

fn task<'a>(m: &'a ManagementSummary, kind: &str) -> &'a sysml_net::sim::ManagementTaskSummary {
    m.tasks
        .iter()
        .find(|t| t.kind == kind)
        .unwrap_or_else(|| panic!("no {kind} in {:?}", m.tasks))
}

fn history(obs: &Observer, path: &str) -> Vec<(f64, f64)> {
    let h = obs
        .history(path)
        .unwrap_or_else(|| panic!("no state {path}"));
    h.iter().map(|&(t, v)| (t as f64 * 1e-9, v)).collect()
}

/// A state's value at time `t`.
fn at(h: &[(f64, f64)], t: f64) -> f64 {
    h.iter()
        .take_while(|(x, _)| *x <= t)
        .last()
        .map_or(0.0, |x| x.1)
}

fn event(kind: ManagementEventKind, at_s: f64) -> ManagementEvent {
    ManagementEvent {
        name: "change".into(),
        kind,
        at_s: Seconds(at_s),
        ..ManagementEvent::default()
    }
}

/// The true offset of a station's clock from the grandmaster, largest in `[from, to]`.
fn worst(obs: &Observer, node: &str, from: f64, to: f64) -> f64 {
    history(obs, &format!("lab.{node}.clock.trueOffsetFromGm"))
        .iter()
        .filter(|(t, _)| (from..=to).contains(t))
        .fold(0.0, |m, (_, v)| m.max(v.abs()))
}

// ---- optional ----

#[test]
fn without_a_controller_nothing_mentions_one() {
    let net = star(3, None);
    let spec = net.to_spec().unwrap();
    assert!(!serde_json::to_string(&spec).unwrap().contains("management"));
    let (s, obs) = run(&net);
    assert!(!serde_json::to_string(&s).unwrap().contains("management"));
    assert!(!obs.paths().iter().any(|p| p.contains("management")));
    let bundle = view::from_run(&spec, &s, &obs, 10).unwrap();
    assert!(!serde_json::to_string(&bundle.nodes)
        .unwrap()
        .contains("management"));
    assert!(bundle.management.is_empty());
    assert!(management_loads(&spec).unwrap().is_empty());
}

#[test]
fn a_controller_that_takes_no_time_changes_no_message_count_and_no_accuracy() {
    let free = SwitchManagement {
        link_speed_bps: BitsPerSecond(1e15),
        link_latency_s: Seconds(0.0),
        ptp_receive: fixed(0.0),
        ptp_transmit: fixed(0.0),
        timestamp_read: fixed(0.0),
        servo_update: fixed(0.0),
        ..SwitchManagement::default()
    };
    let (with, _) = run(&star(4, Some(free)));
    let (without, _) = run(&star(4, None));
    for (a, b) in with.clocks.iter().zip(&without.clocks) {
        assert_eq!(a.syncs_received, b.syncs_received, "{}", a.node);
        assert_eq!(a.servo_state, b.servo_state);
        let (x, y) = (
            a.max_abs_offset_after_settle_s,
            b.max_abs_offset_after_settle_s,
        );
        assert!((x - y).abs() < 20e-9, "{}: {x} against {y}", a.node);
    }
    for (a, b) in with.ports.iter().zip(&without.ports) {
        assert_eq!(a.tx_frames, b.tx_frames, "{}", a.path);
    }
    assert_eq!(mcu(&with).utilization, 0.0);
}

// ---- one CPU ----

#[test]
fn the_cpu_does_exactly_the_messages_of_all_ports() {
    let (s, _) = run(&star(4, Some(SwitchManagement::default())));
    let m = mcu(&s);
    // Per second: 4 ports ask and are asked once; 8 Syncs come in and go out on 3 ports.
    // In: Resp + Resp_FU + Req per port, Sync + FU. Out: Req + Resp + Resp_FU per port, and
    // Sync + FU per downstream port. Timestamps read: Req and Resp per port, Sync per port.
    let per_s = |kind: &str| task(m, kind).done as f64 / 6.0;
    let near = |got: f64, want: f64| assert!((got / want - 1.0).abs() < 0.03, "{got} {want}");
    near(per_s("ptpReceive"), 3.0 * 4.0 + 2.0 * 8.0);
    near(per_s("ptpTransmit"), 3.0 * 4.0 + 2.0 * 3.0 * 8.0);
    near(per_s("timestampRead"), 2.0 * 4.0 + 3.0 * 8.0);
    assert_eq!(m.dropped, 0);
    let cpu: f64 = m.tasks.iter().map(|t| t.cpu_s).sum();
    assert!((cpu / 6.0 - m.utilization).abs() < 1e-9);
    near(m.utilization, m.expected_load);
    // By hand: each in 20 us, + 50 us for the stamp of a Req, a Resp and a Sync, + 20 us for
    // the servo; each out 20 us; each egress stamp 50 us.
    let us = 28.0 * 20.0 + (8.0 + 8.0) * 50.0 + 8.0 * 20.0 + 60.0 * 20.0 + 32.0 * 50.0;
    assert!(
        (m.expected_load - us * 1e-6).abs() < 1e-12,
        "{}",
        m.expected_load
    );
    assert_eq!(m.path, "lab.sw.management");
    assert_eq!((m.node.as_str(), m.port.as_str()), ("sw", "port0"));
}

/// The servo runs for the Follow_Up of the grandmaster only, not for the answers of neighbors.
#[test]
fn a_slow_servo_costs_its_time_once_per_sync() {
    let slow = SwitchManagement {
        servo_update: fixed(1e-3),
        ..SwitchManagement::default()
    };
    let (s, _) = run(&star(4, Some(slow)));
    let m = mcu(&s);
    let ratio = m.utilization / m.expected_load;
    assert!((ratio - 1.0).abs() < 0.03, "{ratio}");
    // Kinds of work that there was none of are not in the list.
    let kinds: Vec<&str> = m.tasks.iter().map(|t| &*t.kind).collect();
    assert_eq!(kinds, ["ptpReceive", "ptpTransmit", "timestampRead"]);
    for t in &m.tasks {
        let (mean, max) = (t.wait_mean_s, t.wait_max_s);
        let least = max / t.done as f64;
        assert!(max > 0.0 && (least..=max).contains(&mean), "{t:?}");
    }
}

#[test]
fn a_task_cut_short_counts_until_then() {
    let mut net = star(2, Some(SwitchManagement::default()));
    let m = management(&mut net);
    m.background_period_s = Some(Seconds(1.0));
    m.background_work = fixed(0.95);
    m.boot_time_s = ms(100.0);
    m.events.push(event(ManagementEventKind::Reboot, 3.0));
    let (s, obs) = run(&net);
    let busy = history(&obs, "lab.sw.management.cpuBusy");
    // One is cut short by the reboot, one by the end of the run.
    assert_eq!((at(&busy, 2.9999), at(&busy, 3.0001)), (1.0, 0.0));
    assert_eq!(busy.last().unwrap().1, 1.0);
    let ends = busy.iter().skip(1).map(|x| x.0).chain([6.0]);
    let total: f64 = busy
        .iter()
        .zip(ends)
        .map(|((t, v), end)| v * (end - t))
        .sum();
    let counted = mcu(&s).utilization * 6.0;
    assert!((counted - total).abs() < 1e-6, "{counted} {total}");
}

#[test]
fn a_quiet_exchange_takes_the_time_of_its_steps() {
    // Only Pdelay, on one cable: no two tasks coincide with the answer to a request.
    let mut net = star(1, Some(SwitchManagement::default()));
    net.gptp.profile.log_sync_interval = 2;
    net.sim.duration_s = Seconds(3.5);
    let (s, _) = run(&net);
    // Req: 72 B at the port and its tag; through the internal port to the CPU.
    let internal = (72.0 + 4.0 + 20.0) * 8.0 / 100e6 + 5e-6;
    let cpu = 20e-6 + 50e-6 + 20e-6;
    // The Req's timestamp is at its start, the rest of it still has to arrive.
    let rest = 72.0 * 8.0 / 1e9;
    let want = rest + internal + cpu + internal;
    let got = mcu(&s).pdelay_turnaround_max_s;
    assert!((got - want).abs() < 0.2e-6, "{got} against {want}");
}

#[test]
fn load_and_waits_grow_with_ports_and_domains() {
    let load = |n: usize| management_loads(&star(n, Some(Default::default())).to_spec().unwrap());
    let l: Vec<f64> = [2, 4, 8].map(|n| load(n).unwrap()[0].1).to_vec();
    // Every further port adds the same.
    assert!(
        ((l[2] - l[1]) / 4.0 - (l[1] - l[0]) / 2.0).abs() < 1e-12,
        "{l:?}"
    );

    let one = star(6, Some(SwitchManagement::default()));
    let two = two_domains(6);
    let ((a, _), (b, _)) = (run(&one), run(&two));
    let residence = |s: &RunSummary| mcu(s).sync_residence_max_s;
    assert!(mcu(&b).utilization > 5.0 * mcu(&a).utilization);
    // The second domain's Syncs hold up the first one's through the CPU alone.
    let wait = |s: &RunSummary| task(mcu(s), "ptpReceive").wait_max_s;
    assert!(wait(&b) > 1.5 * wait(&a), "{} {}", wait(&b), wait(&a));
    assert!(residence(&b) > residence(&a));
}

#[test]
fn work_for_one_thing_holds_up_the_clocks_of_every_port() {
    let quiet = star(4, Some(SwitchManagement::default()));
    let mut busy = quiet.clone();
    let m = management(&mut busy);
    m.background_period_s = Some(ms(47.0));
    m.background_work = fixed(20e-3);
    let ((a, _), (b, _)) = (run(&quiet), run(&busy));
    assert!(mcu(&a).sync_residence_max_s < 1e-3);
    assert!(mcu(&b).sync_residence_max_s > 10e-3);
    assert_eq!(a.warnings, [sysml_ir::checked::WARNING]);
    let said = |what: &str| {
        b.warnings
            .iter()
            .any(|w| w.contains(what) && w.contains("Annex B"))
    };
    assert!(
        said("Sync residence time") && said("Pdelay turnaround time"),
        "{:?}",
        b.warnings
    );
    // Nothing is lost.
    assert_eq!(mcu(&b).dropped, 0);
    // The timestamps are the ports' own, so a wait alone costs little accuracy.
    for (x, y) in a.clocks.iter().zip(&b.clocks) {
        assert!(y.max_abs_offset_after_settle_s < x.max_abs_offset_after_settle_s + 50e-9);
    }

    // The same work, but waiting gPTP goes first: only the task that runs is in the way.
    management(&mut busy).ptp_first = true;
    let (c, _) = run(&busy);
    assert!(task(mcu(&c), "ptpReceive").wait_max_s <= 20e-3 + 1e-3);
    assert!(mcu(&c).utilization > 0.4);
}

/// `star`, with a second, faster domain from `e2`: every station follows both.
fn two_domains(n: usize) -> Network {
    let mut net = star(n, Some(SwitchManagement::default()));
    net.other_domains.push(GptpDomain {
        name: "logs".into(),
        grandmaster: Some("e2".into()),
        profile: GptpProfile {
            log_sync_interval: -7,
            ..GptpProfile::default().in_domain(5)
        },
        ..GptpDomain::default()
    });
    net
}

#[test]
fn a_cpu_held_longer_than_the_sync_interval_spoils_every_clock_of_every_domain() {
    let quiet = two_domains(4);
    let mut held = quiet.clone();
    let m = management(&mut held);
    m.background_period_s = Some(Seconds(1.0));
    m.background_work = fixed(0.6);
    let ((a, _), (b, _)) = (run(&quiet), run(&held));
    let pairs = a.clocks.iter().zip(&b.clocks);
    let slaves: Vec<_> = pairs.filter(|(x, _)| !x.is_grandmaster).collect();
    assert_eq!(slaves.len(), 8, "four followers in each of two domains");
    for (x, y) in slaves {
        let (o, p) = (
            x.max_abs_offset_after_settle_s,
            y.max_abs_offset_after_settle_s,
        );
        let who = format!("{} {:?}: {o} {p}", x.node, x.domain);
        assert!(o < 50e-9 && p > 10.0 * o, "{who}");
        assert!(y.syncs_received < x.syncs_received * 2 / 3, "{who}");
    }
    assert!(mcu(&b).dropped > 100);
    // Pdelay answers get lost as well.
    let lost = |s: &RunSummary| {
        let of = s.ports.iter().filter_map(|p| p.pdelay.as_ref());
        of.map(|d| d.lost).sum::<u64>()
    };
    assert_eq!(lost(&a), 0);
    assert!(lost(&b) > 0);
}

#[test]
fn ptp_first_passes_waiting_work_of_other_kinds() {
    let mut net = star(4, Some(SwitchManagement::default()));
    let m = management(&mut net);
    m.background_period_s = Some(us(400.0));
    m.background_work = Dist {
        kind: DistKind::Exponential,
        mean: us(340.0),
        ..Dist::default()
    };
    m.queue_limit = 1000;
    let fifo = run(&net).0;
    management(&mut net).ptp_first = true;
    let first = run(&net).0;
    let mean = |s: &RunSummary| task(mcu(s), "ptpReceive").wait_mean_s;
    assert!(
        mean(&first) < 0.6 * mean(&fifo),
        "{} {}",
        mean(&first),
        mean(&fifo)
    );
}

#[test]
fn a_cpu_that_cannot_keep_up_drops_messages_and_is_found_before_the_run() {
    let slow = SwitchManagement {
        ptp_receive: fixed(8e-3),
        ptp_transmit: fixed(8e-3),
        queue_limit: 8,
        ..SwitchManagement::default()
    };
    let mut net = star(8, Some(slow));
    net.sim.duration_s = Seconds(20.0);
    let spec = net.to_spec().unwrap();
    let load = management_loads(&spec).unwrap()[0].1;
    assert!(load > 1.0, "{load}");
    let found = |spec: &NetSpec| {
        let (all, _) = check_all(spec);
        all.into_iter().find(|f| f.check == "management_overload")
    };
    let f = found(&spec).unwrap();
    assert!(f.is_error() && f.elements == ["lab.sw"], "{f:?}");
    let (s, obs) = run(&net);
    let m = mcu(&s);
    assert!(m.dropped > 50 && m.utilization > 0.9, "{m:?}");
    assert_eq!(m.max_queue, 8);
    assert_eq!(
        obs.get(obs.id("lab.sw.management.drops").unwrap()),
        m.dropped as f64
    );
    assert!(s.warnings.iter().any(|w| w.contains("the controller lost")));
    // 160 Syncs were due. The ports served last get the fewest, and their clocks part.
    let clock = |n: &str| s.clocks.iter().find(|c| c.node == n).unwrap();
    assert!(clock("e2").syncs_received < 140);
    assert!(clock("e8").syncs_received < 80);
    assert!(clock("e2").max_abs_offset_after_settle_s < 1e-6);
    assert!(clock("e8").max_abs_offset_after_settle_s > 3e-6);
    let p8 = s.ports.iter().find(|p| p.path.ends_with("egress[p8]"));
    assert!(p8.unwrap().pdelay.as_ref().unwrap().lost > 10);

    // Allowed on purpose, near the limit, and with room.
    let mut allowed = net.clone();
    let b: &mut Bridge = allowed.part_mut("sw").unwrap();
    b.allow.push(Allow {
        check: "management_overload".into(),
        reason: "overload study".into(),
    });
    let f = found(&allowed.to_spec().unwrap()).unwrap();
    assert_eq!(f.allowed.as_deref(), Some("overload study"));
    let mut near = net.clone();
    let m = management(&mut near);
    m.ptp_receive = fixed(8e-3 * 0.8 / load);
    m.ptp_transmit = fixed(8e-3 * 0.8 / load);
    let f = found(&near.to_spec().unwrap()).unwrap();
    assert_eq!(f.severity, Severity::Warning);
    assert!(found(&star(8, Some(Default::default())).to_spec().unwrap()).is_none());
}

#[test]
fn the_grandmaster_can_be_the_switch_itself() {
    let mut net = star(4, Some(SwitchManagement::default()));
    net.gptp.grandmaster = Some("sw".into());
    let (s, _) = run(&net);
    for c in s.clocks.iter().filter(|c| c.node != "sw") {
        assert_eq!(c.servo_state, "locked", "{}", c.node);
        assert!(c.max_abs_offset_after_settle_s < 1e-6);
    }
    let m = mcu(&s);
    assert!((m.utilization / m.expected_load - 1.0).abs() < 0.03);

    // While it boots nobody hears from it, and it does not even try to send.
    let m = management(&mut net);
    m.boot_time_s = Seconds(1.5);
    m.events.push(event(ManagementEventKind::Reboot, 3.0));
    let (s, obs) = run(&net);
    let servo = history(&obs, "lab.e2.clock.servo.servoState");
    assert_eq!((at(&servo, 2.9), at(&servo, 4.4)), (2.0, 3.0));
    assert!(s
        .clocks
        .iter()
        .all(|c| c.is_grandmaster || c.servo_state == "locked"));
    assert_eq!(task(mcu(&s), "ptpTransmit").dropped, 0);
}

#[test]
fn a_slow_internal_port_delays_like_a_slow_cable() {
    let mut net = star(4, Some(SwitchManagement::default()));
    management(&mut net).link_speed_bps = mbps(1.0);
    let (s, _) = run(&net);
    let m = mcu(&s);
    // 28 messages a second in and 60 out, 90 B or so each with tag, preamble and gap.
    assert!(m.port_utilization_in > 0.015 && m.port_utilization_in < 0.035);
    assert!(m.port_utilization_out > 1.8 * m.port_utilization_in);

    // One Sync at a time, nothing else on the way: Sync and Follow_Up come in one after the
    // other, then the Sync goes out. 802.1AS: 44 and 76 bytes, + 14 Ethernet, 4 CRC, 4 tag, 20
    // preamble and gap; short frames are padded to 64.
    let mut net = star(2, Some(SwitchManagement::default()));
    net.gptp.profile.log_pdelay_req_interval = 3;
    management(&mut net).link_speed_bps = mbps(1.0);
    let (s, _) = run(&net);
    let bytes = 2.0 * (64.0 + 4.0 + 20.0) + (76.0 + 18.0 + 4.0 + 20.0);
    let want = bytes * 8.0 / 1e6;
    let got = mcu(&s).sync_residence_max_s;
    assert!((got - want).abs() < 0.25e-3, "{got} against {want}");
}

// ---- boot and firmware ----

#[test]
fn a_firmware_update_silences_the_clocks_and_they_come_back() {
    let mut net = star(3, Some(SwitchManagement::default()));
    net.sim.duration_s = Seconds(12.0);
    let m = management(&mut net);
    m.boot_time_s = Seconds(2.0);
    // Eight sectors of 45 ms.
    m.events.push(ManagementEvent {
        image_b: Bytes(8.0 * 4096.0),
        ..event(ManagementEventKind::FirmwareUpdate, 4.0)
    });
    let (s, obs) = run(&net);
    let m = mcu(&s);
    assert_eq!(m.reboots, 1);
    assert!((m.down_s - 2.0).abs() < 1e-9);
    assert_eq!(task(m, "flashWrite").done, 8);

    let states = history(&obs, "lab.sw.management.state");
    let seen: Vec<f64> = states.iter().map(|x| x.1).filter(|v| *v >= 0.0).collect();
    assert_eq!(&seen[seen.len() - 3..], [1.0, 2.0, 0.0], "{states:?}");
    let reboot = states.iter().find(|x| x.1 == 2.0).unwrap().0;
    // The sectors one after the other, with the gPTP of 360 ms in between.
    assert!((4.36..4.40).contains(&reboot), "{reboot}");

    let servo = history(&obs, "lab.e2.clock.servo.servoState");
    assert_eq!(at(&servo, 3.9), 2.0, "locked before");
    assert_eq!(
        at(&servo, reboot + 1.9),
        3.0,
        "holdover while the switch boots"
    );
    assert_eq!(at(&servo, 11.9), 2.0, "locked again");
    let own = history(&obs, "lab.sw.clock.servo.servoState");
    assert_eq!(
        at(&own, reboot + 1.0),
        0.0,
        "the switch forgot its grandmaster"
    );
    assert_eq!(at(&own, 11.9), 2.0);
    assert!(worst(&obs, "e2", 11.0, 12.0) < 1e-6);
    // Messages that met the booting CPU are counted as lost.
    assert!(task(m, "ptpReceive").dropped > 0);

    // Without the CPU's help the flash is written while gPTP goes on.
    let mut dma = net.clone();
    management(&mut dma).flash_blocks_cpu = false;
    let (d, _) = run(&dma);
    assert_eq!(task(mcu(&d), "flashWrite").done, 8);
    assert_eq!(task(mcu(&d), "flashWrite").cpu_s, 0.0);
    assert!(mcu(&d).sync_residence_max_s < 1e-3);
    assert!(m.sync_residence_max_s > 20e-3);
}

#[test]
fn neighbours_lose_as_capable_while_the_controller_boots() {
    let mut net = star(3, Some(SwitchManagement::default()));
    net.gptp.profile.as_capable_static = false;
    net.gptp.profile.allowed_lost_responses = 2;
    net.sim.duration_s = Seconds(16.0);
    let m = management(&mut net);
    m.boot_time_s = Seconds(5.0);
    m.events.push(event(ManagementEventKind::Reboot, 5.0));
    let (s, obs) = run(&net);
    let path = |n: &str| {
        let mut p = obs.paths().iter().filter(|p| p.starts_with(n));
        let p = p.find(|p| p.ends_with("asCapable")).unwrap();
        history(&obs, p)
    };
    for end in ["lab.e2.", "lab.sw."] {
        let h = path(end);
        assert_eq!(at(&h, 4.9), 1.0, "{end}");
        assert_eq!(at(&h, 9.9), 0.0, "{end}");
        assert_eq!(at(&h, 15.9), 1.0, "{end}");
    }
    assert!(s
        .ports
        .iter()
        .all(|p| p.pdelay.as_ref().is_none_or(|d| d.as_capable)));
    // The stations missed answers; the switch did not ask while it was down.
    let lost = |n: &str| {
        let on = s.ports.iter().filter(|p| p.path.starts_with(n));
        on.filter_map(|p| p.pdelay.as_ref())
            .map(|d| d.lost)
            .sum::<u64>()
    };
    assert!(lost("lab.e2") >= 4);
    assert_eq!(lost("lab.sw"), 0);
}

fn with_stream(mut net: Network) -> Network {
    let s = net.stream("data", "e1", "e2");
    s.bytes_per_frame = Some(Bytes(1000.0));
    s.release = Some(Release {
        period_s: Some(ms(10.0)),
        ..Release::default()
    });
    s.packetization = Some(Packetization::default());
    net.sim.warmup_s = Seconds(0.0);
    net
}

#[test]
fn a_boot_leaves_the_data_alone_unless_it_resets_the_switch() {
    let mut net = with_stream(star(3, Some(SwitchManagement::default())));
    let m = management(&mut net);
    m.boot_time_s = Seconds(1.0);
    m.events.push(event(ManagementEventKind::Reboot, 3.0));
    let lost = |net: &Network| run(net).0.streams[0].frames_lost;
    assert_eq!(lost(&net), 0);
    management(&mut net).boot_resets_switch = true;
    assert_eq!(lost(&net), 100);
    management(&mut net).events.clear();
    assert_eq!(lost(&net), 0);
    // Power-on: nothing is forwarded for the boot time, and nobody is synchronized.
    management(&mut net).cold_start = true;
    let (s, obs) = run(&net);
    assert_eq!(s.streams[0].frames_lost, 100);
    assert_eq!(mcu(&s).reboots, 0);
    assert!((mcu(&s).down_s - 1.0).abs() < 1e-9);
    assert_eq!(at(&history(&obs, "lab.sw.management.state"), 0.5), 2.0);
    assert_eq!(s.clocks[1].servo_state, "locked");
}

// ---- settings and tables ----

/// `deny` drops the UDP stream, once it is active.
fn with_deny(net: &mut Network, inactive: bool) {
    let b: &mut Bridge = net.part_mut("sw").unwrap();
    b.tcam.push(TcamRule {
        name: "deny".into(),
        ingress_ports: vec!["p1".into()],
        match_envelope: false,
        normalize_untagged: false,
        counter: None,
        ingress_vlan: None,
        // EtherType of a tagged frame, so gPTP passes.
        offset: 12,
        value: vec![0x81, 0x00],
        mask: vec![0xff, 0xff],
        action: TcamAction::Drop,
        ..sysml_net::net::TcamRule::default()
    });
    if inactive {
        b.management.as_mut().unwrap().inactive_rules = vec!["deny".into()];
    }
}

fn delivered(obs: &Observer) -> Vec<(f64, f64)> {
    history(obs, "lab.data.framesDelivered")
}

#[test]
fn a_rule_acts_when_the_controller_has_written_it() {
    let mut net = with_stream(star(3, Some(SwitchManagement::default())));
    with_deny(&mut net, true);
    let on = ManagementEvent {
        enable_rules: vec!["deny".into()],
        ..event(ManagementEventKind::SettingsUpdate, 2.0)
    };
    management(&mut net).table_write = fixed(0.25);
    management(&mut net).events.push(on.clone());
    let (s, obs) = run(&net);
    // Released every 10 ms; the rule is in the table 0.25 s after the update began.
    let got = delivered(&obs).last().unwrap().1;
    assert!((224.0..=226.0).contains(&got), "{got}");
    assert_eq!(
        s.streams[0].frames_delivered + s.streams[0].frames_lost,
        600
    );
    assert_eq!(task(mcu(&s), "tableWrite").done, 1);
    assert_eq!(task(mcu(&s), "flashWrite").done, 1);

    // Off again later: the frames flow again. Further table entries only take time.
    management(&mut net).events.push(ManagementEvent {
        name: "open".into(),
        disable_rules: vec!["deny".into()],
        table_writes: 2,
        ..event(ManagementEventKind::SettingsUpdate, 4.0)
    });
    let (s, obs) = run(&net);
    let h = delivered(&obs);
    assert!((174.0..=176.0).contains(&(h.last().unwrap().1 - at(&h, 4.2))));
    assert_eq!(task(mcu(&s), "tableWrite").done, 4);

    // A rule that is active from the start needs no event.
    let mut net = with_stream(star(3, Some(SwitchManagement::default())));
    with_deny(&mut net, false);
    assert_eq!(run(&net).0.streams[0].frames_delivered, 0);
}

#[test]
fn rules_are_turned_off_before_others_are_turned_on() {
    let mut net = with_stream(star(3, Some(SwitchManagement::default())));
    with_deny(&mut net, true);
    let b: &mut Bridge = net.part_mut("sw").unwrap();
    let mut old = b.tcam[0].clone();
    old.name = "old".into();
    old.value = vec![0x12, 0x34];
    b.tcam.push(old);
    let m = management(&mut net);
    m.table_write = fixed(0.25);
    m.events.push(ManagementEvent {
        enable_rules: vec!["deny".into()],
        disable_rules: vec!["old".into()],
        ..event(ManagementEventKind::SettingsUpdate, 2.0)
    });
    let (_, obs) = run(&net);
    let got = delivered(&obs).last().unwrap().1;
    assert!((249.0..=251.0).contains(&got), "{got}");
}

#[test]
fn a_full_queue_does_not_stop_a_settings_update() {
    let mut net = star(2, Some(SwitchManagement::default()));
    let m = management(&mut net);
    m.background_period_s = Some(ms(5.0));
    m.background_work = fixed(10e-3);
    m.queue_limit = 2;
    m.events.push(ManagementEvent {
        table_writes: 5,
        ..event(ManagementEventKind::SettingsUpdate, 1.0)
    });
    let (s, _) = run(&net);
    let m = mcu(&s);
    assert!(task(m, "background").dropped > 100);
    for (kind, done) in [("tableWrite", 5), ("flashWrite", 1)] {
        let t = task(m, kind);
        assert_eq!((t.done, t.dropped), (done, 0), "{kind}");
    }
}

/// Flash that writes on its own leaves the CPU free, but the next event waits for it.
#[test]
fn flash_that_does_not_block_takes_its_time_all_the_same() {
    let mut net = with_stream(star(3, Some(SwitchManagement::default())));
    with_deny(&mut net, true);
    let m = management(&mut net);
    m.flash_blocks_cpu = false;
    m.settings_b = Bytes(10.0 * 4096.0); // 450 ms of flash
    m.events = vec![
        event(ManagementEventKind::SettingsUpdate, 1.0),
        ManagementEvent {
            enable_rules: vec!["deny".into()],
            save: false,
            ..event(ManagementEventKind::SettingsUpdate, 1.1)
        },
    ];
    let (s, obs) = run(&net);
    let got = delivered(&obs).last().unwrap().1;
    assert!((144.0..=146.0).contains(&got), "{got}");
    assert_eq!(task(mcu(&s), "flashWrite").done, 10);
    assert_eq!(task(mcu(&s), "flashWrite").cpu_s, 0.0);

    // Without power nothing more is written: four sectors of 45 ms are done by 1.2 s.
    let b: &mut Bridge = net.part_mut("sw").unwrap();
    b.power.off_at_s = Some(Seconds(1.2));
    b.power.on_again_at_s = Some(Seconds(1.21));
    let m = b.management.as_mut().unwrap();
    m.boot_time_s = ms(1.0);
    m.events.truncate(1);
    assert_eq!(task(mcu(&run(&net).0), "flashWrite").done, 4);
}

#[test]
fn a_reboot_brings_back_what_was_saved() {
    let mut net = with_stream(star(3, Some(SwitchManagement::default())));
    with_deny(&mut net, true);
    let m = management(&mut net);
    m.boot_time_s = ms(500.0);
    m.events = vec![
        ManagementEvent {
            enable_rules: vec!["deny".into()],
            save: false,
            ..event(ManagementEventKind::SettingsUpdate, 1.0)
        },
        event(ManagementEventKind::Reboot, 3.0),
    ];
    // Not saved: the rule goes on until the CPU is back and writes the saved table.
    let (_, obs) = run(&net);
    let h = delivered(&obs);
    assert_eq!(at(&h, 1.1), at(&h, 3.45));
    assert!(h.last().unwrap().1 - at(&h, 3.45) > 245.0);
    // Saved: it stays.
    management(&mut net).events[0].save = true;
    let (_, obs) = run(&net);
    let h = delivered(&obs);
    assert_eq!(at(&h, 1.1), h.last().unwrap().1);
}

#[test]
fn events_wait_for_each_other_and_for_the_boot() {
    let mut net = star(2, Some(SwitchManagement::default()));
    let m = management(&mut net);
    m.boot_time_s = Seconds(1.0);
    m.settings_b = Bytes(10.0 * 4096.0);
    m.events = vec![
        event(ManagementEventKind::SettingsUpdate, 1.0), // 450 ms of flash
        event(ManagementEventKind::Reboot, 1.1),
        event(ManagementEventKind::SettingsUpdate, 1.8), // while it boots
    ];
    let (s, obs) = run(&net);
    let boot = history(&obs, "lab.sw.management.state");
    let boot = boot.iter().find(|x| x.1 == 2.0).unwrap().0;
    assert!((1.45..1.47).contains(&boot), "{boot}");
    assert_eq!(task(mcu(&s), "flashWrite").done, 20);
    assert_eq!(mcu(&s).reboots, 1);
}

// ---- settings that cannot work ----

#[test]
fn settings_that_cannot_work_are_refused() {
    let refuse = |change: fn(&mut SwitchManagement), why: &str| {
        let mut net = star(2, Some(SwitchManagement::default()));
        change(management(&mut net));
        let e = simulate(net.to_spec().unwrap()).err().unwrap();
        assert!(e.starts_with("sw.management: ") && e.contains(why), "{e}");
    };
    refuse(|m| m.port = "p1".into(), "`p1`");
    refuse(|m| m.port = String::new(), "name of its own");
    refuse(|m| m.link_speed_bps = BitsPerSecond(0.0), "linkSpeed");
    refuse(|m| m.flash_sector_b = Bytes(f64::NAN), "flashSector");
    refuse(
        |m| m.background_period_s = Some(Seconds(0.0)),
        "backgroundPeriod",
    );
    refuse(|m| m.background_period_s = Some(ns(1.0)), "at least 1 us");
    refuse(|m| m.queue_limit = 0, "queueLimit");
    refuse(|m| m.boot_time_s = Seconds(-1.0), "bootTime");
    refuse(|m| m.inactive_rules = vec!["x".into()], "no TCAM rule `x`");
    refuse(
        |m| {
            m.events = vec![ManagementEvent {
                enable_rules: vec!["y".into()],
                ..ManagementEvent::default()
            }]
        },
        "no TCAM rule `y`",
    );
    refuse(
        |m| {
            m.events = vec![event(ManagementEventKind::Reboot, -1.0)];
        },
        "atTime must not be negative",
    );
}

// ---- the same run every time ----

#[test]
fn runs_repeat_and_follow_the_seed() {
    let mut net = star(4, Some(SwitchManagement::default()));
    let m = management(&mut net);
    m.background_period_s = Some(ms(1.0));
    m.background_work = Dist {
        kind: DistKind::Exponential,
        mean: us(500.0),
        ..Dist::default()
    };
    let text = |net: &Network| serde_json::to_string(&run(net).0).unwrap();
    let a = text(&net);
    assert_eq!(a, text(&net));
    net.sim.seed += 1;
    assert_ne!(a, text(&net));
}

// ---- the model in its other forms ----

/// Every setting away from its default.
fn every_setting() -> SwitchManagement {
    let d = |mean| Dist {
        kind: DistKind::Uniform,
        mean,
        spread: mean / 10.0,
        bound: Seconds(0.0),
    };
    SwitchManagement {
        port: "p0".into(),
        link_speed_bps: gbps(1.0),
        link_latency_s: us(2.0),
        port_tag_b: 8,
        queue_limit: 16,
        ptp_first: true,
        ptp_receive: d(us(10.0)),
        ptp_transmit: d(us(11.0)),
        timestamp_read: d(us(12.0)),
        servo_update: d(us(13.0)),
        table_write: d(us(14.0)),
        background_period_s: Some(ms(10.0)),
        background_work: d(us(15.0)),
        flash_sector_b: kib(2.0),
        flash_sector_write: d(ms(20.0)),
        flash_blocks_cpu: false,
        settings_b: Bytes(5000.0),
        boot_time_s: ms(400.0),
        boot_resets_switch: true,
        cold_start: true,
        events: vec![
            ManagementEvent {
                name: "tune".into(),
                at_s: Seconds(1.5),
                table_writes: 7,
                save: false,
                ..ManagementEvent::default()
            },
            ManagementEvent {
                name: "upgrade".into(),
                kind: ManagementEventKind::FirmwareUpdate,
                at_s: Seconds(2.5),
                image_b: Bytes(1e4),
                ..ManagementEvent::default()
            },
        ],
        ..SwitchManagement::default()
    }
}

const SYSML: &str = r#"
package Lab {
    private import SysmlStdNet::*;
    part def Ecu :> EndStation;
    part def Plain :> Bridge { port p1 : EthPort; port p2 : EthPort; }
    part def Managed :> Plain { part management : SwitchManagement; }
    part lab : NetworkedSensorSystem {
        part a : Ecu; part b : Ecu;
        part plain : Plain;
        part simple : Managed;
        part full : Plain {
            part mcu : SwitchManagement {
                :>> internalPort = "p0"; :>> linkSpeed = 1.0E9 [bit/s]; :>> linkLatency = 2.0E-6 [s];
                :>> portTag = 8.0 [B]; :>> queueLimit = 16; :>> ptpFirst = true;
                attribute :>> ptpReceive { :>> kind = DistributionKind::uniform; :>> mean = 1.0E-5 [s]; :>> spread = 1.0E-6 [s]; }
                attribute :>> ptpTransmit { :>> kind = DistributionKind::uniform; :>> mean = 1.1E-5 [s]; :>> spread = 1.1E-6 [s]; }
                attribute :>> timestampRead { :>> kind = DistributionKind::uniform; :>> mean = 1.2E-5 [s]; :>> spread = 1.2E-6 [s]; }
                attribute :>> servoUpdate { :>> kind = DistributionKind::uniform; :>> mean = 1.3E-5 [s]; :>> spread = 1.3E-6 [s]; }
                attribute :>> tableWrite { :>> kind = DistributionKind::uniform; :>> mean = 1.4E-5 [s]; :>> spread = 1.4E-6 [s]; }
                :>> backgroundPeriod = 0.01 [s];
                attribute :>> backgroundWork { :>> kind = DistributionKind::uniform; :>> mean = 1.5E-5 [s]; :>> spread = 1.5E-6 [s]; }
                :>> flashSector = 2048.0 [B];
                attribute :>> flashSectorWrite { :>> kind = DistributionKind::uniform; :>> mean = 2.0E-2 [s]; :>> spread = 2.0E-3 [s]; }
                :>> flashBlocksCpu = false; :>> settingsSize = 5000.0 [B];
                :>> bootTime = 0.4 [s]; :>> bootResetsSwitch = true; :>> coldStart = true;
                part tune : ManagementEvent { :>> atTime = 1.5 [s]; :>> tableWrites = 7; :>> save = false; }
                part upgrade : ManagementEvent { :>> kind = ManagementEventKind::firmwareUpdate; :>> atTime = 2.5 [s]; :>> imageSize = 1.0E4 [B]; }
            }
        }
        interface l1 : EthLink connect a.eth to plain.p1;
        interface l2 : EthLink connect plain.p2 to simple.p1;
        interface l3 : EthLink connect simple.p2 to full.p1;
        interface l4 : EthLink connect full.p2 to b.eth;
        part gptp : GptpDomain { ref :>> grandmaster = a.clock; }
        part sim : SimulationConfig { :>> duration = 4.0 [s]; :>> warmup = 1.0 [s]; }
    }
}
"#;

fn elaborated(text: &str) -> NetSpec {
    let mut units = sysml_net::reference_units();
    units.retain(|(name, _)| name.contains("StdNet"));
    units.push(("lab.sysml".into(), text.into()));
    let mut spec = elaborate_units(&units, &ElaborateOptions::default()).unwrap();
    spec.warnings.retain(|w| !w.starts_with("lift:"));
    spec
}

fn settings<'a>(spec: &'a NetSpec, node: &str) -> Option<&'a SwitchManagement> {
    let n = &spec.nodes[spec.node_index(node).unwrap()];
    n.bridge.as_ref().unwrap().management.as_ref()
}

fn close(a: &SwitchManagement, b: &SwitchManagement) {
    let round = |m: &SwitchManagement| {
        let mut v = serde_json::to_value(m).unwrap();
        fn go(v: &mut serde_json::Value) {
            match v {
                serde_json::Value::Number(n) => {
                    *v = format!("{:.9e}", n.as_f64().unwrap()).into();
                }
                serde_json::Value::Array(a) => a.iter_mut().for_each(go),
                serde_json::Value::Object(o) => o.values_mut().for_each(go),
                _ => {}
            }
        }
        go(&mut v);
        v
    };
    assert_eq!(round(a), round(b));
}

#[test]
fn sysml_says_the_same() {
    let spec = elaborated(SYSML);
    assert_eq!(spec.warnings, Vec::<String>::new());
    assert_eq!(settings(&spec, "plain"), None);
    // The library's defaults are the Rust type's.
    close(settings(&spec, "simple").unwrap(), &Default::default());
    close(settings(&spec, "full").unwrap(), &every_setting());
    let (s, _) = simulate(spec).unwrap();
    assert_eq!(s.management.len(), 2);
    assert_eq!(s.clocks.last().unwrap().servo_state, "locked");

    let twice = SYSML.replace(
        "part def Managed :> Plain {",
        "part def Managed :> Plain { part another : SwitchManagement;",
    );
    let spec = elaborated(&twice);
    assert_eq!(spec.warnings.len(), 1, "{:?}", spec.warnings);
    assert!(spec.warnings[0].contains("more than one SwitchManagement"));
    let odd = SYSML.replace(
        "ManagementEventKind::firmwareUpdate",
        "ManagementEventKind::upgrade",
    );
    let spec = elaborated(&odd);
    assert!(
        spec.warnings
            .iter()
            .any(|w| w.contains("full.mcu.upgrade.kind")),
        "{:?}",
        spec.warnings
    );
}

/// The network of `tests/generated/managed_switch_import.rs`.
fn managed_switch() -> Network {
    let mut net = with_stream(star(2, Some(every_setting())));
    with_deny(&mut net, true);
    management(&mut net).events[0].enable_rules = vec!["deny".into()];
    Network::from_spec(&net.to_spec().unwrap()).unwrap()
}

#[test]
fn json_and_generated_rust_say_the_same() {
    let net = managed_switch();
    let spec = net.to_spec().unwrap();
    assert_eq!(settings(&spec, "sw").unwrap().inactive_rules, ["deny"]);
    let text = serde_json::to_string(&spec).unwrap();
    assert_eq!(serde_json::from_str::<NetSpec>(&text).unwrap(), spec);
    // A saved network may leave out what it takes from the library.
    let short: SwitchManagement = serde_json::from_str(r#"{"queue_limit": 5}"#).unwrap();
    assert_eq!((short.queue_limit, short.port.as_str()), (5, "port0"));

    let code = rust_source(&net, "managed_switch", "tests/switch_management.rs").unwrap();
    let file = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/generated/managed_switch_import.rs"
    );
    if std::env::var_os("REGENERATE").is_some() {
        std::fs::write(file, &code).unwrap();
        return;
    }
    let kept = std::fs::read_to_string(file).unwrap();
    assert_eq!(
        code, kept,
        "run this test with REGENERATE=1 to write the file again"
    );
    assert_eq!(generated::managed_switch().to_spec().unwrap(), spec);
}

// ---- a run that is edited ----

#[test]
fn a_running_controller_can_be_edited() {
    let mut live = LiveSim::new(star(4, Some(SwitchManagement::default()))).unwrap();
    live.run_until(2.0).unwrap();
    let before = management_of(&live).live.busy_s;
    assert!(before > 0.0);
    assert_eq!(management_of(&live).live.state, "running");
    let changed = live
        .edit(|net| {
            let m = management(net);
            m.background_period_s = Some(ms(10.0));
            m.background_work = fixed(5e-3);
            Ok(())
        })
        .unwrap();
    assert_eq!(changed.len(), 1);
    assert!(
        changed[0].starts_with("lab.sw.management: background_period_s = 0.01, background_work")
    );
    live.run_until(4.0).unwrap();
    let busy = management_of(&live).live.busy_s - before;
    assert!((1.0..1.05).contains(&busy), "{busy}");
    // Off again, and a reboot now; an event of the past does not happen.
    live.edit(|net| {
        let m = management(net);
        m.background_period_s = None;
        m.boot_time_s = ms(700.0);
        m.events = vec![
            event(ManagementEventKind::Reboot, 1.0),
            event(ManagementEventKind::Reboot, 4.0),
        ];
        Ok(())
    })
    .unwrap();
    live.run_until(4.5).unwrap();
    assert_eq!(management_of(&live).live.state, "booting");
    // An unrelated edit does not repeat an event that is due at that very moment or before.
    live.edit(|net| {
        management(net)
            .events
            .push(event(ManagementEventKind::Reboot, 5.5));
        Ok(())
    })
    .unwrap();
    let s = live.finish().unwrap();
    assert_eq!(mcu(&s).reboots, 2);
    assert!((mcu(&s).down_s - 1.2).abs() < 1e-6, "{}", mcu(&s).down_s);

    // A changed setting replaces what was planned before it, and an event that just happened
    // does not happen again.
    let mut live = LiveSim::new(star(2, Some(SwitchManagement::default()))).unwrap();
    let set = |live: &mut LiveSim, at: &[f64], period: f64| {
        live.edit(|net| {
            let m = management(net);
            m.boot_time_s = ms(100.0);
            m.events = at
                .iter()
                .map(|t| event(ManagementEventKind::Reboot, *t))
                .collect();
            m.background_period_s = Some(Seconds(period));
            m.background_work = fixed(1e-3);
            Ok(())
        })
        .unwrap();
    };
    set(&mut live, &[2.0, 3.0], 0.01);
    live.run_until(1.0).unwrap();
    set(&mut live, &[2.0, 4.0], 0.02);
    live.run_until(2.0).unwrap();
    set(&mut live, &[2.0, 4.5], 0.04);
    let s = live.finish().unwrap();
    assert_eq!(mcu(&s).reboots, 2);
    // 100, 50 and 100 of them, but for the 0.2 s of boot.
    let n = task(mcu(&s), "background").done;
    assert!((238..=248).contains(&n), "{n}");

    // Which switch has one, on which port, is fixed for the run; bad settings change nothing.
    let mut live = LiveSim::new(star(2, Some(SwitchManagement::default()))).unwrap();
    live.run_until(1.0).unwrap();
    let spec = live.sim().spec.clone();
    type Edit = fn(&mut Network);
    let refused: [Edit; 4] = [
        |net| management(net).port = "other".into(),
        |net| management(net).cold_start = true,
        |net| net.part_mut::<Bridge>("sw").unwrap().management = None,
        |net| management(net).queue_limit = 0,
    ];
    for edit in refused {
        let r = live.edit(|net| {
            edit(net);
            Ok(())
        });
        assert!(r.is_err());
        assert_eq!(live.sim().spec, spec);
    }
    live.finish().unwrap();
}

/// The model's `after target.bootTime` is asked when it is due: a longer time counts at once.
#[test]
fn a_boot_time_can_change_during_the_boot() {
    let mut live = LiveSim::new(star(2, Some(SwitchManagement::default()))).unwrap();
    let boot_time = |live: &mut LiveSim, s: f64| {
        live.edit(|net| {
            management(net).boot_time_s = Seconds(s);
            Ok(())
        })
        .unwrap();
    };
    live.edit(|net| {
        management(net).events = vec![event(ManagementEventKind::Reboot, 1.0)];
        Ok(())
    })
    .unwrap();
    live.run_until(1.1).unwrap();
    boot_time(&mut live, 0.5);
    live.run_until(1.4).unwrap();
    assert_eq!(management_of(&live).live.state, "booting");
    live.run_until(1.6).unwrap();
    assert_eq!(management_of(&live).live.state, "running");
    let s = live.finish().unwrap();
    assert!((mcu(&s).down_s - 0.5).abs() < 1e-6, "{}", mcu(&s).down_s);
}

fn management_of(live: &LiveSim) -> &SwitchManagement {
    let b: &Bridge = live.model().part("sw").unwrap();
    b.management.as_ref().unwrap()
}

#[test]
fn the_control_protocol_edits_a_controller() {
    let net = star(3, Some(SwitchManagement::default()));
    let mut session = ControlSession::new(LiveSim::new(net).unwrap());
    let patch = |path: &str, value: serde_json::Value| ControlRequest {
        v: 1,
        id: "1".into(),
        actor: None,
        cmd: ControlCommand::Patch {
            ops: vec![PatchOp {
                op: PatchKind::Set,
                path: path.into(),
                value: Some(value),
            }],
            apply_mode: ApplyMode::LiveOnly,
            dry_run: false,
            expected_revision: None,
        },
    };
    for (path, value) in [
        ("nodes.sw.bridge.management.ptp_receive.mean", 1e-3.into()),
        ("nodes.sw.bridge.management.ptp_first", true.into()),
        (
            "nodes.sw.bridge.management.events",
            serde_json::json!([{ "name": "now", "kind": "reboot", "at_s": 0.5 }]),
        ),
    ] {
        let r = session.handle(patch(path, value));
        assert!(r.ok, "{path}: {:?}", r.error);
    }
    let r = session.handle(patch("nodes.sw.bridge.management.port", "x".into()));
    assert!(!r.ok);
}

// ---- display ----

#[test]
fn the_viewer_shows_the_controller_live_and_afterwards() {
    let mut net = star(3, Some(SwitchManagement::default()));
    net.sim.duration_s = Seconds(6.0);
    let m = management(&mut net);
    m.boot_time_s = Seconds(1.0);
    m.background_period_s = Some(ms(10.0));
    m.background_work = fixed(3e-3);
    m.events.push(event(ManagementEventKind::Reboot, 3.05));
    let spec = net.to_spec().unwrap();
    let (s, obs) = run(&net);
    let rec = view::from_run(&spec, &s, &obs, 60).unwrap();
    let mut live = LiveSim::new(net).unwrap();
    let mut lv = LiveView::new(&live, 60);
    assert_eq!(lv.bundle().management.len(), 1);
    assert!(lv.bundle().management[0].cpu.is_empty());
    let rows = lv.advance(&mut live, 60).unwrap();

    let v: &VManagement = &rec.management[0];
    let sw = spec.node_index("sw").unwrap();
    assert_eq!((v.node, v.port.as_str(), v.queue_limit), (sw, "port0", 32));
    assert_eq!((v.cpu.len(), v.state.len()), (60, 60));
    let cpu: f32 = v.cpu.iter().sum::<f32>() * 0.1;
    assert!((cpu as f64 / 6.0 - mcu(&s).utilization).abs() < 1e-4);
    for (b, r) in rows.iter().enumerate() {
        let r = r.management[0];
        assert!(
            (r.cpu - v.cpu[b]).abs() < 1e-3,
            "{b}: {} {}",
            r.cpu,
            v.cpu[b]
        );
        assert_eq!((r.drops, r.state), (v.drops[b], v.state[b]), "bucket {b}");
        assert_eq!(r.queue_max, v.queue_max[b], "bucket {b}");
    }
    assert_eq!(VManagement::STATES[v.state[35] as usize], "booting");
    assert_eq!((v.cpu[35], v.state[45]), (0.0, 0));
    assert!(*v.drops.last().unwrap() > 0 && v.queue_max.iter().any(|q| *q > 0));
    let shown = format!("\"management\":[{{\"node\":{sw}");
    assert!(view::html(&rec).contains(&shown));

    // The rows of a network without a controller are as before.
    let mut live = LiveSim::new(baseline8()).unwrap();
    let mut lv = LiveView::new(&live, 100);
    let row = &lv.advance(&mut live, 1).unwrap()[0];
    assert!(!serde_json::to_string(row).unwrap().contains("management"));
}
