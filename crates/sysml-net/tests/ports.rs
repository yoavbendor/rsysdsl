//! From the queue of a port to the listener: how long a frame takes, where it waits, what has no
//! room, and what is counted. The times are to the nanosecond.

use std::sync::{Arc, Mutex};

use sysml_net::capture::{CaptureRecord, CaptureSink, Direction};
use sysml_net::net::packet::{Packet, DEFAULT_WINDOW};
use sysml_net::net::reference::EcuPart;
use sysml_net::net::*;
use sysml_net::observe::{EventKind, Observer};
use sysml_net::sim::{simulate, LiveSim, NetSim, RunSummary, StreamSummary};

const US: u64 = 1_000;
const MS: u64 = 1_000_000;
/// A frame of 1000 bytes at 1 Gbit/s: with the preamble, and with the gap after it too.
const ARRIVED: u64 = 1008 * 8;
const SENT: u64 = 1020 * 8;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<CaptureRecord>>>);

impl CaptureSink for Capture {
    fn record(&mut self, record: &CaptureRecord) -> std::io::Result<()> {
        self.0.lock().unwrap().push(record.clone());
        Ok(())
    }
}

fn mac(last: u8) -> [u8; 6] {
    [2, 0, 0, 0, 0, last]
}

fn station(net: &mut Network, name: &str, address: u8) {
    let mut ecu = EcuPart::default();
    let port = &mut ecu.ecu.station.eth;
    port.mac = Some(mac(address));
    (port.phy_tx_latency_s, port.phy_rx_latency_s) = (Seconds(0.0), Seconds(0.0));
    net.add_node(name, ecu);
}

fn eth<'a>(net: &'a mut Network, name: &str) -> &'a mut EthPort {
    net.port_mut(name, "eth").unwrap()
}

fn base() -> Network {
    let mut net = Network::new("lab");
    net.sim.duration_s = ms(100.0);
    net.sim.warmup_s = Seconds(0.0);
    net.sim.trace_level = TraceLevel::Full;
    net
}

/// `a` and `b` on one cable without any delay.
fn cable() -> Network {
    let mut net = base();
    station(&mut net, "a", 1);
    station(&mut net, "b", 2);
    net.connect("cable", ("a", "eth"), ("b", "eth"))
        .propagation_delay_s = Seconds(0.0);
    net
}

/// `a` at 1 Gbit/s and `b` at 100 Mbit/s on a switch that takes no time.
fn slow_exit(change: impl FnOnce(&mut Bridge)) -> Network {
    let mut net = base();
    let all = ["p1", "p2"].map(String::from).to_vec();
    let mut sw = Bridge {
        l2: Some(L2Forwarding {
            vlans: [(
                1,
                VlanDomain {
                    fid: 1,
                    ports: all.clone(),
                },
            )]
            .into(),
            pvids: all.iter().map(|p| (p.clone(), 1)).collect(),
            flood_unknown_unicast: all,
            ..L2Forwarding::default()
        }),
        ..Bridge::with_ports(2)
    };
    change(&mut sw);
    net.add_node("sw", sw);
    for (i, node) in ["a", "b"].into_iter().enumerate() {
        station(&mut net, node, i as u8 + 1);
        net.connect(node, (node, "eth"), ("sw", &format!("p{}", i + 1)));
    }
    eth(&mut net, "b").link_speed_bps = mbps(100.0);
    net
}

/// `len` bytes with the checksum.
fn frame(len: usize, tagged: bool) -> Vec<u8> {
    let mut b = [mac(2), mac(1)].concat();
    if tagged {
        b.extend([0x81, 0, 0, 1]);
    }
    b.extend([0x88, 0xb6]);
    b.resize(len - 4, 0);
    b
}

struct Run {
    summary: RunSummary,
    /// When each frame was at its listener, and its bytes.
    got: Vec<(u64, usize)>,
    sim: NetSim,
}

/// Station `a` sends `frames`: when, with which priority, and the bytes.
fn send(net: &Network, frames: &[(u64, u8, Vec<u8>)]) -> Run {
    let mut sim = NetSim::new(net.to_spec().unwrap()).unwrap();
    let got = Arc::new(Mutex::new(Vec::new()));
    let sink = got.clone();
    sim.set_external_rx_handler(Box::new(move |d| {
        let len = d.packet.wire_len() + 4;
        sink.lock().unwrap().push((d.time_ns, len));
    }));
    for (at, pcp, bytes) in frames {
        let packet = Arc::new(Packet::from_external(bytes.clone(), DEFAULT_WINDOW));
        sim.inject_external(*at, "a", "eth", packet, *pcp).unwrap();
    }
    let summary = sim.run();
    let got = got.lock().unwrap().clone();
    Run { summary, got, sim }
}

fn times(run: &Run) -> Vec<u64> {
    run.got.iter().map(|(t, _)| *t).collect()
}

fn history(obs: &Observer, path: &str) -> Vec<(u64, f64)> {
    let h = obs.history(path).unwrap_or_else(|| panic!("no {path}"));
    h.iter().skip(1).copied().collect()
}

// ---- on the wire ----

#[test]
fn a_frame_takes_its_bits_the_cable_and_both_ends() {
    let mut net = cable();
    let bytes = || frame(1000, false);
    assert_eq!(times(&send(&net, &[(MS, 0, bytes())])), [MS + ARRIVED]);
    eth(&mut net, "a").phy_tx_latency_s = ns(200.0);
    eth(&mut net, "b").phy_rx_latency_s = ns(300.0);
    net.links[0].propagation_delay_s = ns(1000.0);
    let r = send(&net, &[(MS, 0, bytes()), (MS, 0, bytes())]);
    let first = MS + ARRIVED + 1500;
    assert_eq!(times(&r), [first, first + SENT]);
    let port = &r.summary.ports[0];
    assert_eq!(port.path, "lab.a.egress[eth]");
    assert_eq!(port.tx_frames, 2);
    let busy = port.utilization * 100.0 * MS as f64;
    assert!((busy - 2.0 * SENT as f64).abs() < 1.0, "{busy}");
}

#[test]
fn a_capture_has_the_time_on_the_cable() {
    let mut net = cable();
    eth(&mut net, "a").phy_tx_latency_s = ns(200.0);
    eth(&mut net, "b").phy_rx_latency_s = ns(300.0);
    net.links[0].propagation_delay_s = ns(1000.0);
    let mut live = LiveSim::new(net).unwrap();
    let capture = Capture::default();
    live.capture_ports(&[], Box::new(capture.clone()));
    let packet = Arc::new(Packet::from_external(frame(1000, false), DEFAULT_WINDOW));
    live.inject_external(MS, "a", "eth", packet, 0).unwrap();
    live.finish().unwrap();
    live.finish_capture().unwrap();
    let records = capture.0.lock().unwrap();
    let at: Vec<_> = records
        .iter()
        .map(|r| (r.port.as_str(), r.time.0))
        .collect();
    // The first bit after the preamble of 64 bits.
    let out = MS + 64 + 200;
    assert_eq!(at, [("lab.a.eth", out), ("lab.b.eth", out + 1000)]);
}

#[test]
fn bit_errors_destroy_frames_as_often_as_their_length_says() {
    let mut net = cable();
    net.links[0].bit_error_rate = 1e-4;
    net.sim.duration_s = Seconds(1.0);
    let frames: Vec<_> = (0..2000)
        .map(|i| (i * 20 * US, 0, frame(1000, false)))
        .collect();
    // 1 - (1 - 1e-4)^8000 = 0.551
    let r = send(&net, &frames);
    let lost = 1.0 - r.got.len() as f64 / 2000.0;
    assert!((lost - 0.551).abs() < 0.04, "{lost}");
    assert_eq!(r.summary.external_dropped, 2000 - r.got.len() as u64);
}

// ---- waiting and room ----

#[test]
fn a_port_has_room_for_as_much_as_it_says() {
    // Three frames in a row; the exit takes ten times as long for each.
    let arrived = |change: fn(&mut Bridge, f64), limit: f64| {
        let frames = [0, 1, 2].map(|i| (i * 10 * US, 0, frame(1000, false)));
        let r = send(&slow_exit(|sw| change(sw, limit)), &frames);
        assert_eq!(r.summary.external_dropped as usize, 3 - r.got.len());
        r.got.len()
    };
    // One is being sent: that one does not wait.
    let bytes: fn(&mut Bridge, f64) = |sw, b| sw.egress.queue_capacity_b = Some(Bytes(b));
    assert_eq!(arrived(bytes, 999.0), 0);
    assert_eq!(arrived(bytes, 1000.0), 2);
    assert_eq!(arrived(bytes, 1999.0), 2);
    assert_eq!(arrived(bytes, 2000.0), 3);
    let count: fn(&mut Bridge, f64) = |sw, n| sw.egress.max_frames = Some(n as u32);
    assert_eq!(arrived(count, 1.0), 2);
    assert_eq!(arrived(count, 2.0), 3);
    // The one that is being sent still is in the shared buffer.
    let shared: fn(&mut Bridge, f64) = |sw, b| sw.shared_buffer_b = Some(Bytes(b));
    assert_eq!(arrived(shared, 999.0), 0);
    assert_eq!(arrived(shared, 1999.0), 1);
    assert_eq!(arrived(shared, 2000.0), 2);
    assert_eq!(arrived(shared, 3000.0), 3);
}

#[test]
fn a_frame_as_long_as_the_limit_passes() {
    let passes = |port: &str, tagged, (rx_untagged, rx_tagged, tx)| {
        let mut net = cable();
        eth(&mut net, port).frame_size_limits = Some(FrameSizeLimits {
            rx_untagged,
            rx_tagged,
            tx,
        });
        !send(&net, &[(0, 0, frame(1000, tagged))]).got.is_empty()
    };
    for tagged in [false, true] {
        assert!(passes("a", tagged, (64, 64, 1000)));
        assert!(!passes("a", tagged, (2000, 2000, 999)));
    }
    assert!(passes("b", false, (1000, 64, 64)));
    assert!(!passes("b", false, (999, 2000, 2000)));
    assert!(passes("b", true, (64, 1000, 64)));
    assert!(!passes("b", true, (2000, 999, 2000)));
}

#[test]
fn a_shaped_port_sends_as_its_bucket_fills() {
    // A bucket of one frame on the wire, filled in 100 us.
    let mut net = cable();
    let ecu: &mut EcuPart = net.part_mut("a").unwrap();
    let nic = &mut ecu.ecu.station.nic;
    nic.shaping_rate_bps = Some(BitsPerSecond(1020.0 * 8.0 / 100e-6));
    nic.shaping_burst_b = Bytes(1020.0);
    let long = || frame(1000, false);
    let r = send(&net, &[(0, 0, long()), (0, 0, long()), (0, 0, long())]);
    assert_eq!(times(&r), [0, 100, 200].map(|us| us * US + ARRIVED));
    // After a pause the bucket is full and no more than that.
    let r = send(
        &net,
        &[(0, 0, long()), (900 * US, 0, long()), (900 * US, 0, long())],
    );
    assert_eq!(times(&r), [0, 900, 1000].map(|us| us * US + ARRIVED));
    // A short frame of higher priority needs a tenth of it, and goes before the long one.
    let r = send(
        &net,
        &[
            (0, 0, long()),
            (0, 0, long()),
            (5 * US, 7, frame(82, false)),
        ],
    );
    let short = 10 * US + 90 * 8;
    assert_eq!(r.got[1].1, 82);
    assert!(r.got[1].0.abs_diff(short) <= 1, "{:?}", r.got);
    assert_eq!(r.got[2], (110 * US + ARRIVED, 1000));
}

// ---- the shared buffer of a switch ----

/// `a` to `b` and `c`, whose cables are slower by ten and by hundred; `d`'s is off.
fn to_three(off: &str) -> Network {
    let mut net = base();
    let all: Vec<_> = (1..=4).map(|i| format!("p{i}")).collect();
    net.add_node(
        "sw",
        Bridge {
            l2: Some(L2Forwarding {
                vlans: [(
                    1,
                    VlanDomain {
                        fid: 1,
                        ports: all.clone(),
                    },
                )]
                .into(),
                pvids: all.iter().map(|p| (p.clone(), 1)).collect(),
                flood_unknown_unicast: all,
                ..L2Forwarding::default()
            }),
            ..Bridge::with_ports(4)
        },
    );
    for (i, node) in ["a", "b", "c", "d"].into_iter().enumerate() {
        station(&mut net, node, i as u8 + 1);
        net.connect(node, (node, "eth"), ("sw", &format!("p{}", i + 1)))
            .propagation_delay_s = Seconds(0.0);
        if i > 0 {
            eth(&mut net, node).link_speed_bps = mbps(if i == 2 { 10.0 } else { 100.0 });
        }
    }
    net.link_mut(off).unwrap().disconnected_at_s = Some(us(1.0));
    net
}

#[test]
fn a_frame_stays_in_the_shared_buffer_until_its_last_copy_has_left() {
    let fast = 1020 * 80;
    let slow = 1020 * 800;
    for off in ["b", "d"] {
        let net = to_three(off);
        let frames = [
            (MS, 0, frame(1000, false)),
            (MS + 100 * US, 0, frame(1000, false)),
        ];
        let r = send(&net, &frames);
        assert_eq!(r.got.len(), 4);
        let held = history(&r.sim.obs, "lab.sw.sharedBufferUsed");
        let first = held[0].0;
        let expected = [
            (first, 1000.0),
            (first + 100 * US, 2000.0),
            (first + slow, 1000.0),
            (first + 2 * slow, 0.0),
        ];
        assert_eq!(held, expected, "{off}");
        assert!(fast < 100 * US);
    }
}

// ---- at the listener ----

fn stream(net: &mut Network, bytes: f64, payload: f64) {
    let s = net.stream("data", "a", "b");
    s.bytes_per_frame = Some(Bytes(bytes));
    s.release = Some(Release {
        period_s: Some(ms(10.0)),
        phase_s: ms(1.0),
        pattern: TxPattern::SingleBurst,
        ..Release::default()
    });
    s.packetization = Some(Packetization {
        udp_payload_b: Bytes(payload),
        ..Packetization::default()
    });
    for node in ["a", "b"] {
        let clock = net.clock_mut(node).unwrap();
        (clock.drift_ppm, clock.start_offset_s) = (Some(0.0), Some(Seconds(0.0)));
    }
}

fn fixed(s: Seconds) -> Dist {
    Dist {
        mean: s,
        ..Dist::default()
    }
}

fn stack<'a>(net: &'a mut Network, node: &str) -> &'a mut HostStack {
    let ecu: &mut EcuPart = net.part_mut(node).unwrap();
    &mut ecu.ecu.station.stack
}

fn run(net: &Network) -> (StreamSummary, RunSummary, Observer) {
    let (r, obs) = simulate(net.to_spec().unwrap()).unwrap();
    (r.streams[0].clone(), r, obs)
}

#[test]
fn the_latency_ends_when_the_listener_has_worked_on_the_frame() {
    let mut net = cable();
    stream(&mut net, 950.0, 1472.0); // 1000 bytes on the wire
    stack(&mut net, "b").rx_processing = fixed(ms(2.0));
    net.pipeline(PipelineSpec {
        name: "work".into(),
        ecu: "b".into(),
        trigger: PipelineTrigger::EthStream {
            stream: "data".into(),
        },
        processing_delay: fixed(ms(1.0)),
        decimation: 1,
        max_in_flight: None,
        emits: vec![],
    });
    let latency = (2 * MS + ARRIVED) as f64 * 1e-9;
    let near = |v: f64| assert!((v - latency).abs() < 1e-12, "{v} {latency}");
    let (s, _, obs) = run(&net);
    assert_eq!((s.frames_released, s.frames_delivered), (10, 10));
    near(s.latency_max_s.unwrap());
    near(s.frame_span_max_s.unwrap());
    let mut events = obs.events.iter();
    let done = events.find(|e| e.kind == EventKind::FrameDone).unwrap();
    let note = "worst datagram latency 2008.064 us, frame span 2008.064 us";
    assert_eq!(done.note, note);
    let state = |name: &str| history(&obs, &format!("lab.data.{name}"));
    near(state("lastLatency")[0].1);
    assert_eq!(state("framesReleased").last(), Some(&(91 * MS, 10.0)));
    // The pipeline starts when the frame is there for it.
    let busy = history(&obs, "lab.pipelines[work].inFlight");
    assert_eq!(busy[0], (MS + 2 * MS + ARRIVED, 1.0));
    // A frame exactly at its deadline is not late.
    for (deadline, late) in [(latency, 0), (latency - 1e-9, 10)] {
        net.streams[0].deadline_s = Some(Seconds(deadline));
        let (s, _, _) = run(&net);
        assert_eq!(s.deadline_misses, late, "{deadline}");
    }
}

/// 4000 bytes of payload in three parts, of 1522, 1522 and 1090 bytes.
fn in_parts() -> Network {
    let mut net = cable();
    stream(&mut net, 4000.0, 4000.0);
    net.sim.duration_s = ms(10.0);
    net
}

#[test]
fn the_parts_of_a_datagram_wait_for_each_other() {
    let mut net = in_parts();
    let (s, _, obs) = run(&net);
    assert_eq!(s.frames_delivered, 1);
    let held = history(&obs, "lab.b.stack.reassemblyBytes");
    let bytes: Vec<_> = held.iter().map(|(_, b)| *b).collect();
    assert_eq!(bytes, [1522.0, 3044.0, 0.0]);
    for (room, fits) in [(4133.0, false), (4134.0, true)] {
        stack(&mut net, "b").reassembly_buffer_b = Bytes(room);
        let (s, _, obs) = run(&net);
        assert_eq!(s.frames_delivered, u64::from(fits));
        assert_eq!(s.frames_lost, u64::from(!fits));
        let drops = history(&obs, "lab.b.stack.reassemblyDrops").len();
        assert_eq!(drops, usize::from(!fits));
    }
}

#[test]
fn parts_without_the_last_one_are_given_up_after_the_timeout() {
    // The switch takes out the part that says there are no more.
    let mut net = slow_exit(|sw| {
        sw.tcam.push(TcamRule {
            name: "last".into(),
            offset: 24,
            value: vec![0],
            mask: vec![0x20],
            action: TcamAction::Drop,
            ..TcamRule::default()
        });
    });
    // As fast as the other cable: the first part is there before the last one is taken out.
    eth(&mut net, "b").link_speed_bps = gbps(1.0);
    stream(&mut net, 4000.0, 4000.0);
    net.sim.duration_s = ms(10.0);
    stack(&mut net, "b").reassembly_timeout_s = ms(5.0);
    let (s, _, obs) = run(&net);
    assert_eq!((s.frames_delivered, s.frames_lost), (0, 1));
    let held = history(&obs, "lab.b.stack.reassemblyBytes");
    assert_eq!(held[0].1, 1522.0);
    assert_eq!(held.last().unwrap(), &(held[0].0 + 5 * MS, 0.0));
}

#[test]
fn a_frame_from_outside_reaches_a_station_with_a_processor() {
    let mut net = cable();
    let ecu: &mut EcuPart = net.part_mut("b").unwrap();
    ecu.ecu.station.processor = Some(Processor::default());
    let r = send(&net, &[(0, 0, frame(1000, false))]);
    assert_eq!(r.got.len(), 1);
    assert!(r.got[0].0 > ARRIVED);
}

// ---- the sender ----

#[test]
fn twice_the_multicast_load_is_each_frame_in_half_the_time() {
    let mut net = cable();
    stream(&mut net, 4000.0, 1000.0);
    net.sim.duration_s = ms(50.0);
    net.streams[0].group = Some("group".into());
    // A frame in four lines over 8 ms.
    let release = net.streams[0].release.as_mut().unwrap();
    release.pattern = TxPattern::PerLineBurst;
    (release.lines_per_frame, release.active_fraction) = (4, 0.8);
    let sent = |load: f64| {
        let mut live = LiveSim::new(net.clone()).unwrap();
        let capture = Capture::default();
        live.capture_ports(&["lab.a.*".into()], Box::new(capture.clone()));
        live.set_multicast_load(load).unwrap();
        live.finish().unwrap();
        live.finish_capture().unwrap();
        let records = capture.0.lock().unwrap();
        let times: Vec<u64> = records.iter().map(|r| r.time.0 - 64).collect();
        times
    };
    let gaps = |t: &[u64]| -> Vec<u64> { t.windows(2).map(|w| w[1] - w[0]).collect() };
    let (once, twice) = (sent(1.0), sent(2.0));
    assert_eq!(once.len(), 5 * 4);
    assert_eq!(gaps(&once[..5]), [2 * MS, 2 * MS, 2 * MS, 4 * MS]);
    // The first frame was on its way already; from the second on it is twice as fast.
    let later: Vec<u64> = twice.iter().copied().filter(|&t| t >= 11 * MS).collect();
    assert_eq!(gaps(&later[..5]), [MS, MS, MS, 2 * MS], "{twice:?}");
}

// ---- rules without tables ----

fn every_frame(action: TcamAction) -> TcamRule {
    TcamRule {
        name: "all".into(),
        offset: 0,
        value: vec![0],
        mask: vec![0],
        action,
        ..TcamRule::default()
    }
}

#[test]
fn a_frame_that_rules_send_in_a_ring_stops() {
    let mut net = base();
    station(&mut net, "a", 1);
    for i in 1..=3 {
        let away = TcamAction::Forward {
            port: "p2".into(),
            queue: None,
            vlan: None,
        };
        let sw = Bridge {
            tcam: vec![every_frame(away)],
            ..Bridge::with_ports(3)
        };
        net.add_node(&format!("sw{i}"), sw);
    }
    net.connect("in", ("a", "eth"), ("sw1", "p3"));
    for (from, to) in [(1, 2), (2, 3), (3, 1)] {
        let (from, to) = (format!("sw{from}"), format!("sw{to}"));
        net.connect(&from, (&from, "p2"), (&to, "p1"));
    }
    let r = send(&net, &[(0, 0, frame(1000, false))]);
    let ports = r.summary.ports.iter().filter(|p| p.path.contains(".sw"));
    assert_eq!(ports.map(|p| p.tx_frames).sum::<u64>(), 32);
    assert_eq!(r.summary.external_dropped, 1);
}

#[test]
fn a_rule_with_several_ports_leaves_timing_to_the_clock() {
    let synced = |rule: Option<TcamRule>| {
        let mut net = slow_exit(|sw| sw.tcam.extend(rule));
        net.gptp.grandmaster = Some("a".into());
        net.sim.duration_s = Seconds(1.0);
        let (r, _) = simulate(net.to_spec().unwrap()).unwrap();
        let clock = r.clocks.iter().find(|c| c.node == "b").unwrap();
        clock.syncs_received
    };
    let vector = every_frame(TcamAction::ForwardVector {
        mode: PortVectorMode::Replace,
        allow_ingress: false,
        outputs: vec![],
        queue: None,
        mirror: None,
    });
    let normal = synced(None);
    assert!(normal > 0);
    assert_eq!(synced(Some(vector)), normal);
}

// ---- what the live view counts ----

#[test]
fn the_view_counts_what_a_switch_passes_on_without_its_timing() {
    for (first, multicast) in [(2, false), (3, true)] {
        let mut net = slow_exit(|sw| {
            let l2 = sw.l2.as_mut().unwrap();
            l2.flood_unknown_multicast = l2.flood_unknown_unicast.clone();
        });
        net.gptp.grandmaster = Some("a".into());
        let mut live = LiveSim::new(net).unwrap();
        let mut view = sysml_net::view::LiveView::new(&live, 10);
        let mut bytes = frame(1000, false);
        bytes[0] = first;
        for i in 1..=3 {
            let packet = Arc::new(Packet::from_external(bytes.clone(), DEFAULT_WINDOW));
            live.inject_external(i * MS, "a", "eth", packet, 0).unwrap();
        }
        let (mut frames, mut size) = (0, 0);
        for row in view.advance(&mut live, 10).unwrap() {
            for (_, _, to_many, n, b) in row.forwarding {
                assert_eq!(to_many, multicast);
                frames += n;
                size += b;
            }
        }
        assert_eq!((frames, size), (3, 3000), "{multicast}");
    }
}

#[test]
fn a_slower_cable_takes_longer_for_each_bit() {
    let mut net = cable();
    eth(&mut net, "b").link_speed_bps = mbps(100.0);
    let mut live = LiveSim::new(net.clone()).unwrap();
    let capture = Capture::default();
    live.capture_ports(&[], Box::new(capture.clone()));
    let packet = Arc::new(Packet::from_external(frame(1000, false), DEFAULT_WINDOW));
    live.inject_external(MS, "a", "eth", packet, 0).unwrap();
    live.finish().unwrap();
    live.finish_capture().unwrap();
    for record in capture.0.lock().unwrap().iter() {
        assert_eq!(record.time.0, MS + 640, "{}", record.port);
    }
    let r = send(&net, &[(MS, 0, frame(1000, false))]);
    assert_eq!(times(&r), [MS + 10 * ARRIVED]);
}

#[test]
fn a_shaped_port_looks_again_when_a_shorter_frame_comes() {
    let mut net = cable();
    let ecu: &mut EcuPart = net.part_mut("a").unwrap();
    let nic = &mut ecu.ecu.station.nic;
    nic.shaping_rate_bps = Some(BitsPerSecond(1020.0 * 8.0 / 100e-6));
    nic.shaping_burst_b = Bytes(1020.0);
    // The second waits until 100 us. At 20 us one comes that needs half the bucket.
    let frames = [
        (0, 0, frame(1000, false)),
        (0, 0, frame(1000, false)),
        (20 * US, 7, frame(490, false)),
    ];
    let r = send(&net, &frames);
    assert_eq!(r.got[1].1, 490);
    assert!(r.got[1].0.abs_diff(50 * US + 498 * 8) <= 1, "{:?}", r.got);
    assert!(r.got[2].0.abs_diff(150 * US + ARRIVED) <= 1, "{:?}", r.got);
}

#[test]
fn a_frame_for_a_port_without_a_cable_is_dropped() {
    let mut net = cable();
    station(&mut net, "c", 3);
    let mut sim = NetSim::new(net.to_spec().unwrap()).unwrap();
    for i in 1..=2 {
        let packet = Arc::new(Packet::from_external(frame(1000, false), DEFAULT_WINDOW));
        sim.inject_external(i * MS, "c", "eth", packet, 0).unwrap();
    }
    assert_eq!(sim.run().external_dropped, 2);
}

/// The release time that the data frames sent by `port` carry (ns).
fn stamps(net: Network, port: &str) -> Vec<u64> {
    let mut live = LiveSim::new(net).unwrap();
    let capture = Capture::default();
    live.capture_ports(&[port.into()], Box::new(capture.clone()));
    live.finish().unwrap();
    live.finish_capture().unwrap();
    let records = capture.0.lock().unwrap();
    let number = |b: &[u8]| u64::from(u32::from_be_bytes(b[..4].try_into().unwrap()));
    let stamp = |r: &CaptureRecord| {
        let bytes = r.packet.bytes();
        // After Ethernet with a VLAN tag, IPv4 and UDP.
        let data = &bytes[18 + 20 + 8..];
        number(data) * 1_000_000_000 + number(&data[4..]) * 1_000
    };
    let sent = records.iter().filter(|r| r.direction == Direction::Egress);
    sent.map(stamp).collect()
}

#[test]
fn a_result_carries_the_time_at_which_the_pipeline_sent_it() {
    let mut net = cable();
    stream(&mut net, 950.0, 1472.0);
    let result = net.stream("result", "b", "a");
    result.bytes_per_frame = Some(Bytes(950.0));
    result.release = Some(Release {
        period_s: Some(ms(10.0)),
        pattern: TxPattern::SingleBurst,
        ..Release::default()
    });
    net.pipeline(PipelineSpec {
        name: "work".into(),
        ecu: "b".into(),
        trigger: PipelineTrigger::EthStream {
            stream: "data".into(),
        },
        processing_delay: fixed(ms(2.0)),
        decimation: 1,
        max_in_flight: None,
        emits: vec!["result".into()],
    });
    let sent = stamps(net, "lab.b.*");
    assert_eq!(sent.len(), 10);
    for (k, t) in sent.iter().enumerate() {
        // The data comes at 1 ms and each 10 ms, and is 8 us on the way.
        let after = t - sent[0];
        assert!(after.abs_diff(k as u64 * 10 * MS) <= 2 * US, "{sent:?}");
        assert_eq!(t % (10 * MS) / MS, 3, "{sent:?}");
    }
}

#[test]
fn timing_that_a_plain_switch_passes_on_is_from_port_to_port() {
    let mut net = slow_exit(|sw| sw.kind = BridgeKind::Transparent);
    net.gptp.grandmaster = Some("a".into());
    net.sim.duration_s = Seconds(1.0);
    let mut live = LiveSim::new(net).unwrap();
    let mut view = sysml_net::view::LiveView::new(&live, 10);
    let bundle = view.bundle().clone();
    let in_switch = |p: usize| bundle.nodes[bundle.ports[p].node].name == "sw";
    let mut passed = 0;
    for row in view.advance(&mut live, 10).unwrap() {
        for (from, to, _, frames, _) in row.timing_activity {
            if to.is_some_and(in_switch) {
                let from = from.expect("a port, not the clock");
                assert!(in_switch(from));
                passed += frames;
            }
        }
    }
    assert!(passed > 0);
}

#[test]
fn a_station_does_not_take_what_is_for_another_one() {
    // The switch does not know where `b` is and sends each frame to `b`, `c` and `d`.
    let mut net = to_three("d");
    for node in ["b", "c"] {
        eth(&mut net, node).link_speed_bps = gbps(1.0);
    }
    net.links
        .iter_mut()
        .for_each(|l| l.disconnected_at_s = None);
    stream(&mut net, 950.0, 1472.0);
    let (s, _, obs) = run(&net);
    assert_eq!((s.frames_released, s.frames_delivered), (10, 10));
    for (node, unwanted) in [("b", 0), ("c", 10), ("d", 10)] {
        let seen = history(&obs, &format!("lab.{node}.stack.unwantedFrames"));
        assert_eq!(seen.len(), unwanted, "{node}");
    }
}

#[test]
fn frames_from_outside_that_find_no_room_are_counted() {
    let mut net = cable();
    let ecu: &mut EcuPart = net.part_mut("b").unwrap();
    ecu.ecu.station.processor = Some(Processor {
        memory_b: Bytes(999.0),
        ..Processor::default()
    });
    let r = send(&net, &[1, 2].map(|i| (i * MS, 0, frame(1000, false))));
    assert_eq!((r.got.len(), r.summary.external_dropped), (0, 2));
}

#[test]
fn the_measured_delay_of_a_cable_begins_where_the_time_is_taken() {
    for (point, delay_ns) in [(TimestampPoint::Phy, 1000.0), (TimestampPoint::Mac, 1500.0)] {
        let mut net = cable();
        for (node, tx, rx) in [("a", 200.0, 300.0), ("b", 200.0, 300.0)] {
            let port = eth(&mut net, node);
            (port.phy_tx_latency_s, port.phy_rx_latency_s) = (ns(tx), ns(rx));
            let clock = net.clock_mut(node).unwrap();
            (clock.drift_ppm, clock.timestamp_point) = (Some(0.0), point);
            (clock.timestamp_resolution_s, clock.timestamp_jitter) = (ns(1.0), Dist::default());
        }
        net.links[0].propagation_delay_s = ns(1000.0);
        net.gptp.grandmaster = Some("a".into());
        net.sim.duration_s = Seconds(3.0);
        let (r, _) = simulate(net.to_spec().unwrap()).unwrap();
        for port in &r.ports {
            let measured = port.pdelay.as_ref().unwrap().mean_link_delay_s * 1e9;
            assert!((measured - delay_ns).abs() < 3.0, "{point:?} {measured}");
        }
    }
}
