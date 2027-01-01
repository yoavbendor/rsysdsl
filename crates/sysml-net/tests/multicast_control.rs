//! A switch's CPU directs multicast (`net::MulticastControl`): listeners join, the CPU keeps the
//! list in its RAM and writes the switch's table, the hardware copies.

use std::cell::RefCell;
use std::rc::Rc;

use sysml_net::capture::{CaptureRecord, CaptureSink, Direction};
use sysml_net::check::check_all;
use sysml_net::net::reference::EcuPart;
use sysml_net::net::*;
use sysml_net::observe::{EventKind, Observer};
use sysml_net::sim::{
    management_loads, simulate, simulate_with_capture, CaptureRequest, LiveSim, ManagementSummary,
    MulticastControlSummary, RunSummary, StreamSummary,
};
use sysml_net::wire;

fn fixed(mean: Seconds) -> Dist {
    Dist {
        mean,
        ..Dist::default()
    }
}

/// Asks every second and wants the answers within 0.1 s.
fn quick() -> MulticastControl {
    MulticastControl {
        query_interval_s: Seconds(1.0),
        max_response_s: ms(100.0),
        ..MulticastControl::default()
    }
}

fn controller(multicast: Option<MulticastControl>) -> Option<SwitchManagement> {
    Some(SwitchManagement {
        multicast,
        ..SwitchManagement::default()
    })
}

/// A frame of 1000 B every 10 ms from `talker` to a group.
fn video(net: &mut Network, name: &str, talker: &str, listener: &str, group: &str) {
    let s = net.stream(name, talker, listener);
    s.group = Some(group.into());
    s.bytes_per_frame = Some(Bytes(1000.0));
    s.release = Some(Release {
        period_s: Some(ms(10.0)),
        phase_s: ms(1.0),
        ..Release::default()
    });
}

/// `cam` and `e1..e3` on switch `sw`, which drops what it does not know. `cam` sends the group
/// `front` to `e1` (stream `v1`) and `e2` (stream `v2`).
fn star(management: Option<SwitchManagement>) -> Network {
    let mut net = Network::new("lab");
    net.add_node(
        "sw",
        Bridge {
            management,
            unknown_multicast: UnknownMulticast::Drop,
            ..Bridge::with_ports(4)
        },
    );
    for (i, name) in ["cam", "e1", "e2", "e3"].into_iter().enumerate() {
        net.add_node(name, EcuPart::default());
        net.connect(name, (name, "eth"), ("sw", &format!("p{}", i + 1)));
    }
    net.gptp.grandmaster = Some("cam".into());
    video(&mut net, "v1", "cam", "e1", "front");
    video(&mut net, "v2", "cam", "e2", "front");
    net.sim.duration_s = Seconds(4.0);
    net.sim.warmup_s = Seconds(0.0);
    net
}

fn directed() -> Network {
    star(controller(Some(quick())))
}

fn bridge<'a>(net: &'a mut Network, node: &str) -> &'a mut Bridge {
    net.part_mut(node).unwrap()
}

fn cpu<'a>(net: &'a mut Network, node: &str) -> &'a mut SwitchManagement {
    bridge(net, node).management.as_mut().unwrap()
}

fn control<'a>(net: &'a mut Network, node: &str) -> &'a mut MulticastControl {
    cpu(net, node).multicast.as_mut().unwrap()
}

fn stream_mut<'a>(net: &'a mut Network, name: &str) -> &'a mut Stream {
    net.streams.iter_mut().find(|s| s.name == name).unwrap()
}

fn run(net: &Network) -> (RunSummary, Observer) {
    simulate(net.to_spec().unwrap()).unwrap()
}

fn stream<'a>(r: &'a RunSummary, name: &str) -> &'a StreamSummary {
    r.streams.iter().find(|s| s.name == name).unwrap()
}

fn managed<'a>(r: &'a RunSummary, node: &str) -> &'a ManagementSummary {
    r.management.iter().find(|m| m.node == node).unwrap()
}

fn of_cpu<'a>(r: &'a RunSummary, node: &str) -> &'a MulticastControlSummary {
    managed(r, node).multicast.as_ref().unwrap()
}

fn done(r: &RunSummary, node: &str, kind: &str) -> u64 {
    let tasks = &managed(r, node).tasks;
    tasks.iter().find(|t| t.kind == kind).map_or(0, |t| t.done)
}

fn history(obs: &Observer, path: &str) -> Vec<(f64, f64)> {
    let h = obs.history(path).unwrap_or_else(|| panic!("no {path}"));
    h.iter().map(|&(t, v)| (t as f64 * 1e-9, v)).collect()
}

/// A state's value at time `t`.
fn at(obs: &Observer, path: &str, t: f64) -> f64 {
    let h = history(obs, path);
    h.iter()
        .take_while(|(x, _)| *x <= t)
        .last()
        .map_or(0.0, |x| x.1)
}

/// Frames of a stream delivered in `[from, to]`.
fn delivered(obs: &Observer, stream: &str, from: f64, to: f64) -> f64 {
    let path = format!("lab.{stream}.framesDelivered");
    at(obs, &path, to) - at(obs, &path, from)
}

const ENTRIES: &str = "lab.sw.multicastTable.entries";
const MISSES: &str = "lab.sw.multicastTable.misses";

// ---- joining ----

#[test]
fn frames_flow_once_the_cpu_has_written_the_table() {
    let (r, obs) = run(&directed());
    // The joins of t = 0 are through before the first frame at 1 ms.
    let c = of_cpu(&r, "sw");
    assert_eq!((c.joins, c.leaves, c.expired), (2, 0, 0));
    assert_eq!((c.refused_memory, c.refused_table), (0, 0));
    assert_eq!(c.max_listeners, 2);
    assert_eq!(c.max_memory_b, 128);
    for v in ["v1", "v2"] {
        assert_eq!(stream(&r, v).frames_lost, 0);
        assert_eq!(delivered(&obs, v, 0.0, 4.0), 400.0);
    }
    assert_eq!(at(&obs, ENTRIES, 0.0), 0.0);
    assert_eq!(at(&obs, ENTRIES, 4.0), 1.0);
    assert_eq!(at(&obs, MISSES, 4.0), 0.0);
    // One group: both had joined when the CPU came to write its entry.
    assert_eq!(done(&r, "sw", "tableWrite"), 1);
    // Nobody at e3 asked, so nothing went there.
    assert_eq!(at(&obs, "lab.e3.stack.unwantedFrames", 4.0), 0.0);
}

#[test]
fn a_join_takes_the_time_of_its_steps() {
    let mut net = directed();
    net.streams.truncate(1);
    stream_mut(&mut net, "v1").join_at_s = Some(Seconds(1.5123));
    let c = cpu(&mut net, "sw");
    c.link_latency_s = us(5.0);
    c.table_write = fixed(us(100.0));
    c.multicast.as_mut().unwrap().message_work = fixed(us(30.0));
    let (r, _) = run(&net);
    // The report is 64 B at 1 Gbit/s, with its preamble; then (64 + 4 + 20) B at 100 Mbit/s.
    let front = 72.0 * 8.0 / 1e9;
    let internal = 88.0 * 8.0 / 1e8 + 5e-6;
    let want = front + internal + 30e-6 + 100e-6;
    let took = of_cpu(&r, "sw").join_delay_max_s.unwrap();
    assert!((want..want + 1e-6).contains(&took), "{took} {want}");
}

#[test]
fn a_busy_cpu_lets_listeners_wait() {
    let delay = |work: Seconds| {
        let mut net = directed();
        cpu(&mut net, "sw").background_period_s = Some(ms(10.0));
        cpu(&mut net, "sw").background_work = fixed(work);
        // At a moment of its own, long after the start.
        stream_mut(&mut net, "v2").join_at_s = Some(Seconds(2.0));
        stream_mut(&mut net, "v1").join_at_s = Some(Seconds(1.0));
        let (r, _) = run(&net);
        (
            of_cpu(&r, "sw").join_delay_max_s.unwrap(),
            stream(&r, "v2").frames_lost,
        )
    };
    let (quiet, lost) = delay(us(10.0));
    assert!(quiet < 0.5e-3 && lost == 0, "{quiet} {lost}");
    let (busy, _) = delay(ms(9.5));
    assert!(busy > 10.0 * quiet, "{busy} {quiet}");
}

#[test]
fn a_late_listener_gets_and_misses_nothing_before_it_joins() {
    let mut net = directed();
    stream_mut(&mut net, "v2").join_at_s = Some(Seconds(1.005));
    stream_mut(&mut net, "v2").leave_at_s = Some(Seconds(3.005));
    let (r, obs) = run(&net);
    assert_eq!(delivered(&obs, "v2", 0.0, 1.005), 0.0);
    assert_eq!(delivered(&obs, "v2", 1.005, 3.005), 200.0);
    assert_eq!(delivered(&obs, "v2", 3.005, 4.0), 0.0);
    let v2 = stream(&r, "v2");
    assert_eq!((v2.frames_released, v2.frames_lost), (200, 0));
    // The switch sends it nothing before and after: its port is not in the table.
    assert_eq!(at(&obs, "lab.e2.stack.unwantedFrames", 4.0), 0.0);
    assert_eq!(delivered(&obs, "v1", 0.0, 4.0), 400.0);
    assert_eq!(of_cpu(&r, "sw").leaves, 1);
}

/// `directed`, where `v2` is left 1 us after its frame number 100 has set out, and when that is.
fn leaves_with_a_frame_under_way() -> (Network, f64) {
    let mut net = directed();
    let released = history(&run(&net).1, "lab.v2.framesReleased");
    let sent = released.iter().find(|x| x.1 == 100.0).unwrap().0;
    stream_mut(&mut net, "v2").leave_at_s = Some(Seconds(sent + 1e-6));
    (net, sent)
}

#[test]
fn a_frame_under_way_to_one_who_leaves_is_not_lost() {
    let (mut net, sent) = leaves_with_a_frame_under_way();
    let (r, obs) = run(&net);
    let v2 = stream(&r, "v2");
    assert_eq!((v2.frames_lost, v2.in_flight_at_end), (0, 0));
    // The last one does not count as sent to it.
    assert_eq!(at(&obs, "lab.v2.framesReleased", 4.0), 100.0);
    assert_eq!((v2.frames_released, v2.frames_delivered), (99, 99));
    // The same frame is on its way to the other, who stays.
    let v1 = stream(&r, "v1");
    assert_eq!((v1.frames_released, v1.frames_delivered), (400, 400));

    // Frames of the time before the results begin do not count, the last one neither.
    net.sim.warmup_s = Seconds(sent + 0.5e-6);
    let v2 = stream(&run(&net).0, "v2").clone();
    assert_eq!((v2.frames_released, v2.frames_delivered), (0, 0));
}

#[test]
fn a_talker_with_no_listener_sends_and_the_switch_stops_it() {
    let mut net = directed();
    net.streams.truncate(1);
    stream_mut(&mut net, "v1").join_at_s = Some(Seconds(2.0));
    let (r, obs) = run(&net);
    let misses = at(&obs, MISSES, 1.9995);
    assert!((199.0..=200.0).contains(&misses), "{misses}");
    assert_eq!(stream(&r, "v1").frames_lost, 0);
    assert_eq!(delivered(&obs, "v1", 0.0, 4.0), 200.0);
}

// ---- limits ----

#[test]
fn a_full_ram_refuses_a_listener() {
    let mut net = directed();
    stream_mut(&mut net, "v2").join_at_s = Some(Seconds(0.5));
    control(&mut net, "sw").memory_b = Bytes(100.0);
    let (r, obs) = run(&net);
    let c = of_cpu(&r, "sw");
    assert_eq!((c.joins, c.max_listeners, c.max_memory_b), (1, 1, 64));
    assert!(c.refused_memory >= 2, "it asks again: {c:?}");
    assert_eq!(stream(&r, "v1").frames_lost, 0);
    assert_eq!(delivered(&obs, "v2", 0.0, 4.0), 0.0);
    assert_eq!(stream(&r, "v2").frames_lost, 350);
    assert!(r.warnings.iter().any(|w| w.contains("RAM")));
    assert_eq!(
        at(&obs, "lab.sw.management.multicast.refused", 4.0),
        c.refused_memory as f64
    );
}

#[test]
fn a_group_without_a_table_entry_gets_one_when_another_leaves() {
    let mut net = directed();
    video(&mut net, "rear", "cam", "e3", "rear");
    bridge(&mut net, "sw").multicast_entries = Some(1);
    stream_mut(&mut net, "rear").join_at_s = Some(Seconds(1.0));
    for v in ["v1", "v2"] {
        stream_mut(&mut net, v).leave_at_s = Some(Seconds(2.5));
    }
    let (r, obs) = run(&net);
    assert_eq!(of_cpu(&r, "sw").refused_table, 1);
    assert_eq!(at(&obs, "lab.sw.management.multicast.refused", 2.0), 1.0);
    assert_eq!(delivered(&obs, "rear", 0.0, 2.5), 0.0);
    assert!(delivered(&obs, "rear", 2.5, 4.0) >= 149.0);
    assert_eq!(delivered(&obs, "v1", 0.0, 2.5), 250.0);
    assert!(r.warnings.iter().any(|w| w.contains("multicast table")));
}

#[test]
fn a_ram_for_exactly_two_listeners_takes_two() {
    let mut net = directed();
    control(&mut net, "sw").memory_b = Bytes(128.0);
    let (r, _) = run(&net);
    let c = of_cpu(&r, "sw");
    assert_eq!((c.joins, c.refused_memory, c.max_memory_b), (2, 0, 128));
    // And nothing is said about limits that were not reached.
    let about = |w: &&String| w.contains("multicast") || w.contains("controller");
    assert_eq!(r.warnings.iter().find(about), None);
}

/// Of the groups that stay, one has its entry already: the free place is for the other.
#[test]
fn a_free_table_entry_goes_to_the_group_that_has_none() {
    let mut net = directed();
    video(&mut net, "rear", "cam", "e3", "rear");
    video(&mut net, "side", "cam", "e3", "side");
    bridge(&mut net, "sw").multicast_entries = Some(2);
    stream_mut(&mut net, "side").join_at_s = Some(Seconds(1.0));
    stream_mut(&mut net, "rear").leave_at_s = Some(Seconds(2.0));
    let (_, obs) = run(&net);
    assert_eq!(delivered(&obs, "side", 0.0, 2.0), 0.0);
    assert!(delivered(&obs, "side", 2.0, 4.0) >= 199.0);
    assert_eq!(delivered(&obs, "v1", 0.0, 4.0), 400.0);
}

// ---- a listener or a switch that goes away ----

#[test]
fn a_listener_joins_when_its_software_runs() {
    let mut net = directed();
    let e2: &mut EcuPart = net.part_mut("e2").unwrap();
    e2.ecu.station.power.boot_time_s = Seconds(1.0);
    let (r, obs) = run(&net);
    let listeners = "lab.sw.management.multicast.listeners";
    assert_eq!(at(&obs, listeners, 0.99), 1.0);
    assert_eq!(at(&obs, listeners, 1.01), 2.0);
    assert_eq!(of_cpu(&r, "sw").joins, 2);
}

#[test]
fn a_silent_listener_is_forgotten_after_two_rounds() {
    let mut net = directed();
    net.sim.duration_s = Seconds(6.0);
    let e2: &mut EcuPart = net.part_mut("e2").unwrap();
    e2.ecu.station.power.off_at_s = Some(Seconds(1.55));
    let (r, obs) = run(&net);
    let listeners = "lab.sw.management.multicast.listeners";
    // Heard of until 1.0 to 1.1 s. At 3 s it may still have missed two rounds and be about to
    // answer, at 4 s no more.
    assert_eq!(at(&obs, listeners, 3.9), 2.0);
    assert_eq!(at(&obs, listeners, 4.1), 1.0);
    let c = of_cpu(&r, "sw");
    assert_eq!((c.expired, c.leaves), (1, 0));
    assert_eq!(delivered(&obs, "v1", 0.0, 6.0), 600.0);
}

fn reboot(net: &mut Network, switch: &str, resets_switch: bool) {
    let c = cpu(net, switch);
    c.boot_time_s = ms(200.0);
    c.boot_resets_switch = resets_switch;
    c.events = vec![ManagementEvent {
        name: "again".into(),
        kind: ManagementEventKind::Reboot,
        at_s: Seconds(1.5),
        ..ManagementEvent::default()
    }];
}

#[test]
fn a_reboot_forgets_the_list_and_asks_again() {
    let mut net = directed();
    control(&mut net, "sw").query_interval_s = Seconds(60.0);
    reboot(&mut net, "sw", false);
    let (r, obs) = run(&net);
    let listeners = "lab.sw.management.multicast.listeners";
    assert_eq!(at(&obs, listeners, 1.6), 0.0);
    assert_eq!(at(&obs, listeners, 1.85), 2.0);
    // The switch core went on with its table meanwhile, also while only one had answered.
    for v in ["v1", "v2"] {
        assert_eq!(stream(&r, v).frames_lost, 0, "{v}");
    }
    assert_eq!(at(&obs, ENTRIES, 1.6), 1.0);
}

#[test]
fn who_left_during_the_reboot_leaves_the_table_after_the_answers() {
    let mut net = directed();
    control(&mut net, "sw").query_interval_s = Seconds(60.0);
    net.sim.duration_s = Seconds(6.0);
    reboot(&mut net, "sw", false);
    // Both its messages come while the CPU boots.
    cpu(&mut net, "sw").boot_time_s = Seconds(1.2);
    stream_mut(&mut net, "v2").leave_at_s = Some(Seconds(1.55));
    let (_, obs) = run(&net);
    let unwanted = "lab.e2.stack.unwantedFrames";
    assert!(at(&obs, unwanted, 3.0) > 100.0);
    // The CPU runs at 2.7 s; 0.1 s for the answers, and twice 1 s in case one gets lost.
    assert!(at(&obs, unwanted, 4.79) > at(&obs, unwanted, 4.77));
    assert_eq!(at(&obs, unwanted, 4.81), at(&obs, unwanted, 6.0));
    assert_eq!(delivered(&obs, "v1", 0.0, 6.0), 600.0);
}

#[test]
fn a_reboot_that_resets_the_switch_stops_multicast_until_it_is_learnt() {
    let mut net = directed();
    control(&mut net, "sw").query_interval_s = Seconds(60.0);
    reboot(&mut net, "sw", true);
    let (r, obs) = run(&net);
    assert_eq!(at(&obs, ENTRIES, 1.6), 0.0);
    assert_eq!(at(&obs, ENTRIES, 4.0), 1.0);
    let v1 = stream(&r, "v1");
    // 0.2 s of boot, and up to 0.1 s until its answer.
    assert!((20..=31).contains(&v1.frames_lost), "{}", v1.frames_lost);
    assert!(at(&obs, MISSES, 4.0) > 0.0);
    assert_eq!(delivered(&obs, "v1", 2.0, 4.0), 200.0);
}

/// While the CPU learns again who listens, what it had planned before the reboot is void: the end
/// of an earlier round of answers, the next query, a join to be repeated.
#[test]
fn a_reboot_ends_what_was_under_way() {
    let mut net = directed();
    control(&mut net, "sw").max_response_s = Seconds(1.0);
    control(&mut net, "sw").query_interval_s = Seconds(60.0);
    // It starts at 0.1 s, so all have answered by 3.1 s; the second boot ends at 3.0 s.
    cpu(&mut net, "sw").cold_start = true;
    reboot(&mut net, "sw", false);
    let c = cpu(&mut net, "sw");
    c.boot_time_s = ms(100.0);
    c.events[0].at_s = Seconds(2.9);
    let (r, obs) = run(&net);
    // Both are in the table until they have answered, as late as 4 s.
    let lost = |v: &str| stream(&r, v).frames_lost;
    let first = (lost("v1"), lost("v2"));
    assert!(first.0 <= 110 && first.1 <= 110, "{first:?}");
    for v in ["v1", "v2"] {
        assert!(delivered(&obs, v, 2.9, 3.99) >= 109.0, "{v}");
    }

    let mut net = directed();
    reboot(&mut net, "sw", false);
    // At 0 and 1 s, then from the end of the boot at 1.7 s on.
    let asked = igmp(&net, "lab.e1.eth", Direction::Ingress);
    let asked: Vec<f64> = asked.iter().map(|m| m.0).collect();
    assert_eq!(asked.len(), 5, "{asked:?}");
    for (t, want) in asked.iter().zip([0.0, 1.0, 1.7, 2.7, 3.7]) {
        assert!((t - want).abs() < 1e-3, "{asked:?}");
    }

    // The supply fails while it boots, and is back before that boot would have ended at 1.7 s.
    let power = &mut bridge(&mut net, "sw").power;
    power.off_at_s = Some(Seconds(1.6));
    power.on_again_at_s = Some(Seconds(1.65));
    let asked = igmp(&net, "lab.e1.eth", Direction::Ingress);
    let asked: Vec<f64> = asked.iter().map(|m| m.0).collect();
    assert_eq!(asked.len(), 5, "{asked:?}");
    assert!((asked[2] - 1.85).abs() < 1e-3, "{asked:?}");

    let mut net = two_switches(controller(Some(quick())), controller(Some(quick())));
    stream_mut(&mut net, "v1").join_at_s = Some(Seconds(1.45));
    reboot(&mut net, "b", false);
    cpu(&mut net, "b").boot_time_s = ms(10.0);
    // Before the reboot, and after it again, twice.
    assert_eq!(reports(&net, "lab.b.p1", JOIN).len(), 3);
}

/// Without multicast control the entries are fixed. A reset clears them all the same, and the CPU
/// writes them again before the switch forwards.
#[test]
fn a_reset_clears_the_fixed_entries_too() {
    let mut net = star(controller(None));
    reboot(&mut net, "sw", true);
    cpu(&mut net, "sw").table_write = fixed(ms(50.0));
    let (r, obs) = run(&net);
    let entries = history(&obs, ENTRIES);
    let changes: Vec<f64> = entries.iter().map(|e| e.1).collect();
    assert_eq!(changes, [1.0, 0.0, 1.0]);
    assert!((entries[1].0 - 1.5).abs() < 1e-3);
    assert!((entries[2].0 - 1.75).abs() < 1e-3, "{entries:?}");
    assert_eq!(done(&r, "sw", "tableWrite"), 1);
    assert_eq!(at(&obs, MISSES, 4.0), 0.0);
    assert_eq!(delivered(&obs, "v2", 1.51, 1.75), 0.0);
    assert_eq!(delivered(&obs, "v2", 2.0, 4.0), 200.0);
    // A second reset while the entries are still to be written loses none of them.
    let mut again = cpu(&mut net, "sw").events[0].clone();
    again.name = "third".into();
    again.at_s = Seconds(1.72);
    cpu(&mut net, "sw").events.push(again);
    let (_, obs) = run(&net);
    assert_eq!(at(&obs, ENTRIES, 4.0), 1.0);
}

// ---- several switches ----

/// `cam` - `a` - `b` - `e1`, and `e2` on `a`. Both listen to `cam`.
fn two_switches(a: Option<SwitchManagement>, b: Option<SwitchManagement>) -> Network {
    let mut net = Network::new("lab");
    for (name, management) in [("a", a), ("b", b)] {
        let unknown_multicast = UnknownMulticast::Drop;
        net.add_node(
            name,
            Bridge {
                management,
                unknown_multicast,
                ..Bridge::with_ports(3)
            },
        );
    }
    for name in ["cam", "e1", "e2"] {
        net.add_node(name, EcuPart::default());
    }
    net.connect("l1", ("cam", "eth"), ("a", "p1"));
    net.connect("l2", ("a", "p2"), ("b", "p1"));
    net.connect("l3", ("b", "p2"), ("e1", "eth"));
    net.connect("l4", ("a", "p3"), ("e2", "eth"));
    net.gptp.grandmaster = Some("cam".into());
    video(&mut net, "v1", "cam", "e1", "front");
    video(&mut net, "v2", "cam", "e2", "front");
    net.sim.duration_s = Seconds(4.0);
    net.sim.warmup_s = Seconds(0.0);
    net
}

#[test]
fn a_switch_joins_towards_the_talker_for_its_listeners() {
    let both = || controller(Some(quick()));
    let mut net = two_switches(both(), both());
    stream_mut(&mut net, "v1").join_at_s = Some(Seconds(1.0));
    stream_mut(&mut net, "v1").leave_at_s = Some(Seconds(2.0));
    let (r, obs) = run(&net);
    // `a` hears of e1 from `b`, whose CPU takes its time first.
    let (a, b) = (of_cpu(&r, "a"), of_cpu(&r, "b"));
    assert_eq!((a.joins, a.leaves), (2, 1));
    assert_eq!((b.joins, b.leaves), (1, 1));
    assert_eq!(delivered(&obs, "v1", 1.0, 2.0), 100.0);
    assert_eq!(stream(&r, "v1").frames_lost, 0);
    // Outside that second nothing of the group crosses the cable between them.
    assert_eq!(at(&obs, "lab.b.multicastTable.misses", 4.0), 0.0);
    assert_eq!(delivered(&obs, "v2", 0.0, 4.0), 400.0);
}

/// Each CPU is asked for the gPTP of its own ports: three at `a`, two at `b`.
#[test]
fn the_expected_load_is_that_of_the_own_ports() {
    let mut net = two_switches(controller(None), controller(None));
    net.sim.duration_s = Seconds(10.0);
    let (r, _) = run(&net);
    for name in ["a", "b"] {
        let m = managed(&r, name);
        let ratio = m.utilization / m.expected_load;
        assert!((ratio - 1.0).abs() < 0.05, "{name}: {ratio}");
    }
}

#[test]
fn a_plain_switch_passes_the_messages_on() {
    let mut net = two_switches(controller(Some(quick())), None);
    stream_mut(&mut net, "v1").join_at_s = Some(Seconds(1.0));
    net.sim.duration_s = Seconds(6.0);
    let (r, obs) = run(&net);
    assert_eq!(delivered(&obs, "v1", 0.0, 6.0), 500.0);
    // It answers the queries that come through `b`, else it would be off the list by now.
    let a = of_cpu(&r, "a");
    assert_eq!((a.joins, a.expired), (2, 0));
}

#[test]
fn a_switch_that_comes_up_late_learns_who_listens() {
    let slow = MulticastControl {
        query_interval_s: Seconds(100.0),
        ..quick()
    };
    let mut net = two_switches(controller(Some(slow.clone())), controller(Some(slow)));
    // The cable between the switches is plugged in at 2 s, long before the next round.
    let l2 = net.links.iter_mut().find(|l| l.name == "l2").unwrap();
    l2.connected_at_s = Seconds(2.0);
    let (_, obs) = run(&net);
    assert_eq!(delivered(&obs, "v1", 0.0, 2.0), 0.0);
    let after = delivered(&obs, "v1", 2.0, 4.0);
    assert!(after >= 180.0, "{after}");
}

/// Every change is told twice, unless it does not hold any more.
#[test]
fn a_change_is_told_twice() {
    let both = || controller(Some(quick()));
    let mut net = two_switches(both(), both());
    stream_mut(&mut net, "v1").join_at_s = Some(Seconds(1.5));
    for port in ["lab.e1.eth", "lab.b.p1"] {
        let joins = reports(&net, port, JOIN);
        assert_eq!(joins.len(), 2, "{port}");
        // The second one at a random moment of the next second.
        let after = joins[1] - joins[0];
        assert!((0.001..0.999).contains(&after), "{port}: {after}");
        assert_eq!(reports(&net, port, LEAVE).len(), 0);
    }
    // It leaves again before it would have said it a second time.
    stream_mut(&mut net, "v1").leave_at_s = Some(Seconds(1.501));
    for port in ["lab.e1.eth", "lab.b.p1"] {
        let told = (reports(&net, port, JOIN), reports(&net, port, LEAVE));
        assert_eq!((told.0.len(), told.1.len()), (1, 2), "{port}");
    }
}

#[test]
fn every_query_is_answered_once_by_those_it_asks() {
    let mut net = directed();
    net.sim.duration_s = Seconds(3.5);
    // Two groups at e1, the second over IPv6. A join at 1.5 s is no reason to ask again.
    video(&mut net, "six", "cam", "e1", "six");
    stream_mut(&mut net, "six").packetization = Some(Packetization {
        ip_version: IpVersion::Ipv6,
        ..Packetization::default()
    });
    stream_mut(&mut net, "v2").join_at_s = Some(Seconds(1.5));
    let asked = igmp(&net, "lab.e1.eth", Direction::Ingress);
    assert_eq!(asked.len(), 4);
    assert_eq!(reports(&net, "lab.e1.eth", LISTENS).len(), 4);
    let frames = on_the_wire(&net, "e1");
    let mld = |kind: u8, record: u8| {
        let b = frames.iter().map(|(_, b)| b);
        let b = b.filter(|b| b[12..14] == [0x86, 0xdd] && b[20] == 0);
        b.filter(|b| b[62] == kind && (kind == 130 || b[70] == record))
            .count()
    };
    assert_eq!((mld(130, 0), mld(143, LISTENS)), (4, 4));
}

/// A listener with two ports hears the group at the one it listens at.
#[test]
fn a_listener_with_two_ports_listens_at_one() {
    let mut net = two_legs();
    net.sim.duration_s = Seconds(1.0);
    net.sim.warmup_s = Seconds(0.0);
    let (r, obs) = run(&net);
    let s = stream(&r, "v");
    assert!(s.frames_delivered >= 99 && s.frames_lost == 0, "{s:?}");
    assert_eq!(at(&obs, "zone.ecu.stack.unwantedFrames", 1.0), 0.0);
}

sysml_net::network! {
    fn two_legs() -> Network = "zone";
    nodes {
        sw: Bridge [a, b] {}
        cam: Sensor [eth] {}
        ecu: Ecu [left, right] {}
    }
    links {
        one: cam.eth <-> sw.a {}
        two: ecu.right <-> sw.b {}
    }
    streams { v: cam.eth -> ecu.right {
        group = Some("front".into());
        bytes_per_frame = Some(Bytes(1000.0));
        release = Some(Release { period_s: Some(ms(10.0)), ..Release::default() });
    } }
    with |net| { net.gptp.grandmaster = Some("ecu".into()); }
}

/// A cable that is plugged in while the CPU boots is asked with all the others afterwards.
#[test]
fn a_cpu_that_boots_does_not_ask_at_a_new_port() {
    let dropped = |plugged: Seconds| {
        let mut net = directed();
        reboot(&mut net, "sw", false);
        let e3 = net.links.iter_mut().find(|l| l.name == "e3").unwrap();
        e3.connected_at_s = plugged;
        let (r, _) = run(&net);
        let tasks = managed(&r, "sw").tasks.iter();
        let about = tasks.filter(|t| t.kind == "multicastMessage");
        about.map(|t| t.dropped).sum::<u64>()
    };
    assert_eq!(dropped(Seconds(1.6)), dropped(Seconds(0.0)));
}

// ---- software forwarding ----

/// The table has no room at all, so every packet goes to the CPU.
fn in_software() -> Network {
    let mut net = directed();
    bridge(&mut net, "sw").multicast_entries = Some(0);
    control(&mut net, "sw").software_forwarding = true;
    net
}

#[test]
fn the_cpu_forwards_what_the_table_does_not_have() {
    let (r, obs) = run(&in_software());
    for v in ["v1", "v2"] {
        assert_eq!(delivered(&obs, v, 0.0, 4.0), 400.0);
        assert_eq!(stream(&r, v).frames_lost, 0);
    }
    assert_eq!(done(&r, "sw", "multicastForward"), 400);
    assert_eq!(at(&obs, "lab.e3.stack.unwantedFrames", 4.0), 0.0);
    // Twice over the internal port of 100 Mbit/s and through the CPU: far later than in hardware.
    let slow = stream(&r, "v1").latency_mean_s.unwrap();
    let fast = stream(&run(&directed()).0, "v1").latency_mean_s.unwrap();
    assert!(slow > fast + 2.0 * 85e-6 + 50e-6, "{slow} {fast}");
    // Its RAM held the packet meanwhile, next to the two listeners.
    let held = of_cpu(&r, "sw").max_memory_b;
    assert!((128 + 1000..128 + 1200).contains(&held), "{held}");
    let used = "lab.sw.management.multicast.memoryUsed";
    assert_eq!(at(&obs, used, 4.0), 128.0);
}

#[test]
fn a_burst_that_the_ram_cannot_hold_is_lost() {
    let mut net = in_software();
    control(&mut net, "sw").memory_b = Bytes(3500.0);
    control(&mut net, "sw").forward_work = fixed(ms(1.0));
    let v = net.streams.iter_mut();
    v.for_each(|s| s.bytes_per_frame = Some(Bytes(12000.0)));
    let (r, _) = run(&net);
    let c = of_cpu(&r, "sw");
    assert!(c.packets_refused > 0 && c.max_memory_b <= 3500, "{c:?}");
    assert_eq!(stream(&r, "v1").frames_delivered, 0);
    assert_eq!(stream(&r, "v1").frames_lost, 400);
    assert!(r.warnings.iter().any(|w| w.contains("software forwarding")));
    let tasks = &managed(&r, "sw").tasks;
    let forward = tasks.iter().find(|t| t.kind == "multicastForward");
    assert_eq!(forward.unwrap().dropped, c.packets_refused);
}

#[test]
fn a_reboot_loses_the_packets_that_wait() {
    let mut net = in_software();
    control(&mut net, "sw").forward_work = fixed(ms(9.0));
    reboot(&mut net, "sw", false);
    let (r, obs) = run(&net);
    let v1 = stream(&r, "v1");
    assert!((20..=32).contains(&v1.frames_lost), "{}", v1.frames_lost);
    assert_eq!(
        v1.frames_released,
        v1.frames_lost + v1.frames_delivered + v1.in_flight_at_end
    );
    // What waited gave its RAM back.
    let used = "lab.sw.management.multicast.memoryUsed";
    assert_eq!(at(&obs, used, 1.6), 0.0);
    assert!(at(&obs, used, 4.0) < 1300.0);
}

#[test]
fn forwarding_in_software_disturbs_the_clocks_unless_they_go_first() {
    let wait = |ptp_first: bool, software: bool| {
        let mut net = in_software();
        control(&mut net, "sw").software_forwarding = software;
        control(&mut net, "sw").forward_work = fixed(ms(1.0));
        cpu(&mut net, "sw").ptp_first = ptp_first;
        let v = net.streams.iter_mut();
        v.for_each(|s| s.bytes_per_frame = Some(Bytes(12000.0)));
        let (r, _) = run(&net);
        let tasks = &managed(&r, "sw").tasks;
        let ptp = tasks.iter().find(|t| t.kind == "ptpReceive").unwrap();
        ptp.wait_max_s
    };
    let (alone, together, first) = (wait(false, false), wait(false, true), wait(true, true));
    assert!(
        together > 3e-3 && together > 5.0 * alone,
        "{together} {alone}"
    );
    assert!(first < together / 2.0, "{first} {together}");
}

#[test]
fn the_expected_load_is_that_of_every_packet() {
    let load = |net: &Network| management_loads(&net.to_spec().unwrap()).unwrap()[0].1;
    let mut net = in_software();
    control(&mut net, "sw").forward_work = fixed(ms(2.0));
    // 100 packets a second.
    let more = load(&net) - load(&directed());
    assert!((more - 0.2).abs() < 1e-3, "{more}");
}

#[test]
fn too_much_software_forwarding_is_found_before_the_run() {
    let mut net = in_software();
    control(&mut net, "sw").forward_work = fixed(ms(11.0));
    let spec = net.to_spec().unwrap();
    let (found, _) = check_all(&spec);
    let overload = found.iter().find(|f| f.check == "management_overload");
    assert!(overload.unwrap().message.contains("multicast"), "{found:?}");
    // With room in the table the CPU has nothing to forward.
    bridge(&mut net, "sw").multicast_entries = None;
    let (found, _) = check_all(&net.to_spec().unwrap());
    assert!(!found.iter().any(|f| f.check == "management_overload"));
}

// ---- on the wire ----

#[derive(Clone, Default)]
struct Collect(Rc<RefCell<Vec<CaptureRecord>>>);

impl CaptureSink for Collect {
    fn record(&mut self, record: &CaptureRecord) -> std::io::Result<()> {
        self.0.borrow_mut().push(record.clone());
        Ok(())
    }
}

/// What `node`'s port sent (`Egress`) and got, in bytes.
fn on_the_wire(net: &Network, node: &str) -> Vec<(Direction, Vec<u8>)> {
    let sink = Collect::default();
    let request = CaptureRequest {
        ports: vec![format!("*.{node}.*")],
        sink: Box::new(sink.clone()),
    };
    simulate_with_capture(net.to_spec().unwrap(), None, Some(request)).unwrap();
    let records = sink.0.borrow();
    let bytes = records.iter();
    bytes
        .map(|r| (r.direction, r.packet.bytes().to_vec()))
        .collect()
}

const LISTENS: u8 = 2;
const LEAVE: u8 = 3;
const JOIN: u8 = 4;

/// The IGMP messages of `port` (in or out): when, and for a report its record type.
fn igmp(net: &Network, port: &str, way: Direction) -> Vec<(f64, Option<u8>)> {
    let sink = Collect::default();
    let request = CaptureRequest {
        ports: vec![port.into()],
        sink: Box::new(sink.clone()),
    };
    simulate_with_capture(net.to_spec().unwrap(), None, Some(request)).unwrap();
    let records = sink.0.borrow();
    let mut out = Vec::new();
    for r in records.iter().filter(|r| r.direction == way) {
        let b = r.packet.bytes();
        if b[12..14] == [0x08, 0x00] && b[23] == 2 {
            let record = (b[38] == 0x22).then(|| b[46]);
            out.push((r.time.0 as f64 * 1e-9, record));
        }
    }
    out
}

/// When `port` sent reports with this record.
fn reports(net: &Network, port: &str, record: u8) -> Vec<f64> {
    let sent = igmp(net, port, Direction::Egress).into_iter();
    sent.filter(|m| m.1 == Some(record)).map(|m| m.0).collect()
}

/// The log names them, each with its own number, and has their size.
#[test]
fn the_log_shows_the_messages() {
    for (version, bytes) in [(IpVersion::Ipv4, [64, 64]), (IpVersion::Ipv6, [94, 94])] {
        let mut net = directed();
        net.sim.trace_level = TraceLevel::Full;
        for s in &mut net.streams {
            s.packetization = Some(Packetization {
                ip_version: version,
                ..Packetization::default()
            });
        }
        let (_, obs) = run(&net);
        let sent = obs.events.iter();
        let sent = sent.filter(|e| e.what == "multicast control" && e.at.contains(".e1."));
        let sent: Vec<_> = sent.filter(|e| e.kind == EventKind::Transmit).collect();
        assert!(sent.len() >= 6, "two joins, four answers: {}", sent.len());
        assert!(sent.windows(2).all(|w| w[0].seq < w[1].seq));
        for e in sent {
            assert_eq!((e.dgram, e.frag), (0, 0));
            assert!(bytes.contains(&e.bytes), "{}", e.bytes);
        }
    }
}

#[test]
fn joins_and_queries_are_igmp_version_3() {
    let mut net = directed();
    control(&mut net, "sw").query_interval_s = Seconds(300.0);
    control(&mut net, "sw").max_response_s = Seconds(10.0);
    stream_mut(&mut net, "v1").leave_at_s = Some(Seconds(2.0));
    net.sim.duration_s = Seconds(12.0);
    let frames = on_the_wire(&net, "e1");
    let igmp = |b: &Vec<u8>| b[12..14] == [0x08, 0x00] && b[23] == 2;
    let igmp: Vec<_> = frames.iter().filter(|(_, b)| igmp(b)).collect();
    for (_, b) in &igmp {
        assert_eq!(b.len(), 60);
        assert_eq!((b[14], b[22]), (0x46, 1), "router alert, one hop");
        assert_eq!(b[34..38], [0x94, 4, 0, 0]);
        let end = 14 + usize::from(u16::from_be_bytes([b[16], b[17]]));
        assert_eq!(wire::checksum(&b[14..38], 0), 0);
        assert_eq!(wire::checksum(&b[38..end], 0), 0);
    }
    let sent = |out: Direction| igmp.iter().filter(move |(d, _)| *d == out).map(|(_, b)| b);
    let queries: Vec<_> = sent(Direction::Ingress).collect();
    assert_eq!(queries.len(), 1);
    let q = queries[0];
    assert_eq!(q[..6], [1, 0, 0x5e, 0, 0, 1]);
    assert_eq!(q[30..34], [224, 0, 0, 1]);
    // 10 s as 100 tenths; 300 s = (1 0010) << 4 + ... in the code of RFC 3376, 4.1.7: 288 s.
    assert_eq!((q[38], q[39], q[46], q[47]), (0x11, 100, 2, 0x92));
    // Twice a join, twice a leave (it left before its answer was due, or answered once).
    let group = wire::group_ipv4(0);
    let records: Vec<u8> = sent(Direction::Egress)
        .map(|b| {
            assert_eq!(b[..6], [1, 0, 0x5e, 0, 0, 0x16]);
            assert_eq!(b[30..34], [224, 0, 0, 22]);
            assert_eq!(b[38..46], [0x22, 0, b[40], b[41], 0, 0, 0, 1]);
            assert_eq!(b[50..54], group);
            b[46]
        })
        .collect();
    let count = |record| records.iter().filter(|r| **r == record).count();
    assert_eq!((count(4), count(3)), (2, 2), "{records:?}");
    assert!(count(2) <= 1);
}

#[test]
fn over_ipv6_they_are_mld_version_2() {
    let mut net = directed();
    for s in &mut net.streams {
        s.packetization = Some(Packetization {
            ip_version: IpVersion::Ipv6,
            ..Packetization::default()
        });
    }
    let (r, _) = run(&net);
    assert_eq!(stream(&r, "v1").frames_delivered, 400);
    let frames = on_the_wire(&net, "e1");
    let mld = |b: &Vec<u8>| b[12..14] == [0x86, 0xdd] && b[20] == 0 && b[54] == 58;
    let mld: Vec<_> = frames.iter().filter(|(_, b)| mld(b)).collect();
    let types: Vec<u8> = mld.iter().map(|(_, b)| b[62]).collect();
    assert!(types.contains(&130) && types.contains(&143), "{types:?}");
    for (_, b) in &mld {
        assert_eq!(b[21], 1, "one hop");
        assert_eq!(b[22..24], [0xfe, 0x80], "from a link-local address");
        let message = &b[62..54 + usize::from(u16::from_be_bytes([b[18], b[19]]))];
        let mut pseudo = b[22..54].to_vec();
        pseudo.extend((message.len() as u32).to_be_bytes());
        pseudo.extend([0, 0, 0, 58]);
        pseudo.extend(message);
        assert_eq!(wire::checksum(&pseudo, 0), 0);
    }
    let report = &mld.iter().find(|(_, b)| b[62] == 143).unwrap().1;
    assert_eq!(report[..6], [0x33, 0x33, 0, 0, 0, 0x16]);
    assert_eq!((report[70], &report[74..90]), (4, &wire::group_ipv6(0)[..]));
}

// ---- the same as before, and refused ----

/// When all have joined, the table is the one that a switch without control has from the start.
#[test]
fn it_ends_with_the_table_of_a_switch_without_control() {
    let with = |control: Option<MulticastControl>| {
        let mut net = two_switches(controller(control.clone()), controller(control));
        video(&mut net, "back", "e1", "cam", "back");
        video(&mut net, "back2", "e1", "e2", "back");
        let (_, obs) = run(&net);
        let streams = ["v1", "v2", "back", "back2"];
        let got = streams.map(|s| delivered(&obs, s, 1.0, 4.0));
        let entries = ["a", "b"].map(|n| at(&obs, &format!("lab.{n}.multicastTable.entries"), 4.0));
        (got, entries)
    };
    assert_eq!(with(Some(quick())), with(None));
}

#[test]
fn a_run_repeats_and_nothing_speaks_of_it_without_control() {
    let text = |net: &Network| serde_json::to_string(&run(net).0).unwrap();
    let mut net = directed();
    reboot(&mut net, "sw", true);
    assert_eq!(text(&net), text(&net));
    let plain = star(controller(None));
    let (r, obs) = run(&plain);
    assert!(r.management[0].multicast.is_none());
    assert!(!obs
        .paths()
        .iter()
        .any(|p| p.contains("management.multicast")));
    let spec = serde_json::to_string(&plain.to_spec().unwrap()).unwrap();
    assert!(!spec.contains("join_at") && !spec.contains("message_work"));
}

#[test]
fn settings_that_cannot_work_are_refused() {
    let refused = |change: &dyn Fn(&mut Network), why: &str| {
        let mut net = directed();
        change(&mut net);
        let e = simulate(net.to_spec().unwrap()).err().expect(why);
        assert!(e.contains(why), "{e}");
    };
    refused(&|n| control(n, "sw").memory_b = Bytes(0.0), "memory");
    refused(
        &|n| control(n, "sw").membership_b = Bytes(0.0),
        "membershipSize",
    );
    refused(
        &|n| control(n, "sw").query_interval_s = Seconds(0.0),
        "queryInterval",
    );
    refused(
        &|n| control(n, "sw").max_response_s = Seconds(1.0),
        "maxResponseTime",
    );
    refused(&|n| bridge(n, "sw").tcam_only = true, "tcamOnly");
    refused(&|n| n.streams[0].join_at_s = Some(Seconds(-1.0)), "joinAt");
    refused(
        &|n| {
            n.streams[0].join_at_s = Some(Seconds(2.0));
            n.streams[0].leave_at_s = Some(Seconds(2.0));
        },
        "leaveAt must be after joinAt",
    );
    refused(
        &|n| {
            n.streams[0].group = None;
            n.streams[0].join_at_s = Some(Seconds(2.0));
        },
        "needs a multicast `group`",
    );
    refused(
        &|n| {
            cpu(n, "sw").multicast = None;
            n.streams[0].leave_at_s = Some(Seconds(2.0));
        },
        "needs a switch whose controller directs multicast",
    );
}

#[test]
fn a_run_can_change_the_settings_but_not_whether_it_is_there() {
    let mut net = in_software();
    control(&mut net, "sw").software_forwarding = false;
    let mut live = LiveSim::new(net).unwrap();
    live.run_until(1.0).unwrap();
    let changed = live.edit(|net| {
        control(net, "sw").software_forwarding = true;
        Ok(())
    });
    assert_eq!(changed.unwrap().len(), 1);
    live.run_until(4.0).unwrap();
    let e = live.edit(|net| {
        cpu(net, "sw").multicast = None;
        Ok(())
    });
    assert!(e.unwrap_err().contains("cannot change during a run"));
    let r = live.finish().unwrap();
    assert_eq!(done(&r, "sw", "multicastForward"), 300);
}

#[test]
fn the_text_form_says_the_same() {
    let text = "
net Lab {
  duration 4 s
  gptp grandmaster cam
  sensor cam [eth: 1 Gbps]
  ecu e1 [eth: 1 Gbps]
  switch sw [a b: 1 Gbps] {
    multicast_control memory 4096 query_interval 10 s max_response 1 s software
    management 5000
    multicast_entries 4
    unknown_multicast drop
  }
  link l1 cam.eth <-> sw.a delay 20 ns
  link l2 sw.b <-> e1.eth
  stream v cam.eth -> e1.eth { bytes 1000; period 10 ms; group front; join_at 1 s; leave_at 3 s }
}";
    let mut net = sysml_net::net::text::parse(text).unwrap();
    let sw = bridge(&mut net, "sw");
    assert_eq!(sw.multicast_entries, Some(4));
    assert_eq!(sw.unknown_multicast, UnknownMulticast::Drop);
    let management = sw.management.clone().unwrap();
    assert_eq!(management.ptp_receive.mean, us(200.0));
    let want = MulticastControl {
        memory_b: Bytes(4096.0),
        query_interval_s: Seconds(10.0),
        max_response_s: Seconds(1.0),
        software_forwarding: true,
        ..MulticastControl::default()
    };
    assert_eq!(management.multicast, Some(want));
    let (r, _) = run(&net);
    assert_eq!(stream(&r, "v").frames_delivered, 200);
    let bad = text.replace("software", "hardware");
    let e = sysml_net::net::text::parse(&bad).unwrap_err();
    assert!(e.contains("memory, query_interval"), "{e}");
}
