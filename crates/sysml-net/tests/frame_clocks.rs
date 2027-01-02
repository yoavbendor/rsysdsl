//! When cameras and periodic pipelines start a frame, to the nanosecond; what they do when they
//! are too busy; and which ones are refused.

use sysml_net::net::packet::{Packet, DEFAULT_WINDOW};
use sysml_net::net::reference::EcuPart;
use sysml_net::net::*;
use sysml_net::observe::Observer;
use sysml_net::sim::{simulate, NetSim, PipelineSummary, RunSummary};

/// A station `ecu`, and `gm`, on one cable. Neither clock is off.
fn lab() -> Network {
    let mut net = Network::new("lab");
    for node in ["gm", "ecu"] {
        net.add_node(node, EcuPart::default());
        let clock = net.clock_mut(node).unwrap();
        (clock.drift_ppm, clock.start_offset_s) = (Some(0.0), Some(Seconds(0.0)));
    }
    net.connect("cable", ("gm", "eth"), ("ecu", "eth"));
    net.sim.duration_s = ms(50.0);
    net.sim.warmup_s = Seconds(0.0);
    net.sim.trace_level = TraceLevel::Full;
    net
}

/// 100 frames a second of 1000 bytes, each 1 ms on the way.
fn camera(phase_ms: f64) -> MipiChannelSpec {
    MipiChannelSpec {
        name: "cam".into(),
        camera: "front".into(),
        ecu: "ecu".into(),
        port: "csi0".into(),
        virtual_channel: 0,
        lanes: 1,
        lane_rate_bps: BitsPerSecond(8e6),
        frame_rate_hz: Hertz(100.0),
        phase_s: ms(phase_ms),
        active_fraction: 0.1,
        bytes_per_frame: Bytes(1000.0),
        rx_fifo_bytes: None,
        sync: FrameSync::FreeRunning,
        drift_ppm: None,
    }
}

/// 100 ticks a second, with 0.1 ms of work each.
fn ticker(phase_ms: f64, sync: FrameSync) -> PipelineSpec {
    PipelineSpec {
        name: "work".into(),
        ecu: "ecu".into(),
        trigger: PipelineTrigger::Periodic {
            fps: Hertz(100.0),
            phase_s: ms(phase_ms),
            sync,
            inputs: vec![],
            require_fresh_input: false,
        },
        processing_delay: fixed(0.1),
        decimation: 1,
        max_in_flight: None,
        emits: vec![],
    }
}

fn fixed(ms: f64) -> Dist {
    Dist {
        mean: Seconds(ms * 1e-3),
        ..Dist::default()
    }
}

fn run(net: &Network) -> (RunSummary, Observer) {
    simulate(net.to_spec().unwrap()).unwrap()
}

fn history(obs: &Observer, path: &str) -> Vec<(u64, f64)> {
    obs.history(path).unwrap().iter().skip(1).copied().collect()
}

/// When the camera's frames started (ns).
fn frames(net: &Network) -> Vec<u64> {
    let (_, obs) = run(net);
    let received = history(&obs, "lab.mipi[cam].framesReceived");
    received.iter().map(|(t, _)| t - 1_000_000).collect()
}

/// When the pipeline ticked (ns).
fn ticks(net: &Network) -> Vec<u64> {
    let (_, obs) = run(net);
    let busy = history(&obs, "lab.pipelines[work].inFlight");
    let before = [0.0].into_iter().chain(busy.iter().map(|(_, n)| *n));
    let started = busy.iter().zip(before).filter(|((_, n), old)| n > old);
    started.map(|((t, _), _)| *t).collect()
}

fn with_camera(change: impl FnOnce(&mut MipiChannelSpec)) -> Network {
    let (mut net, mut cam) = (lab(), camera(0.0));
    change(&mut cam);
    net.mipi_channel(cam);
    net
}

fn with_ticker(phase_ms: f64, sync: FrameSync) -> Network {
    let mut net = lab();
    net.pipeline(ticker(phase_ms, sync));
    net
}

/// The times `first + k * period` (ms) in 50 ms less `end`, all within 2 ns of `got`.
fn every(got: &[u64], first: f64, period: f64, end: f64) {
    let count = ((50.0 - end - first) / period).floor() as usize + 1;
    let expected: Vec<f64> = (0..count)
        .map(|k| (first + k as f64 * period) * 1e6)
        .collect();
    assert_eq!(got.len(), count, "{got:?} for {expected:?}");
    for (got, expected) in got.iter().zip(&expected) {
        assert!((*got as f64 - expected).abs() <= 2.0, "{got} {expected}");
    }
}

// ---- without a clock that is off ----

#[test]
fn a_camera_starts_at_its_phase_and_then_each_period() {
    for (phase, first) in [(0.0, 0.0), (3.0, 3.0), (-4.0, 6.0), (-25.0, 5.0)] {
        let net = with_camera(|c| c.phase_s = ms(phase));
        every(&frames(&net), first, 10.0, 1.0);
    }
}

#[test]
fn a_camera_with_a_fast_clock_starts_sooner() {
    // 10 % fast: a period of 9.0909 ms. The phase is the time of the first frame, not of its clock.
    let period = 10.0 / 1.1;
    for (phase, first) in [
        (0.0, 0.0),
        (3.0, 3.0),
        (-4.0, period - 4.0),
        (-9.5, 2.0 * period - 9.5),
    ] {
        let net = with_camera(|c| (c.phase_s, c.drift_ppm) = (ms(phase), Some(1e5)));
        every(&frames(&net), first, period, 1.0);
    }
}

// ---- on the clock of a station ----

#[test]
fn a_pipeline_ticks_when_the_clock_of_its_ecu_says_so() {
    // The clock starts at 12 ms and is 1 % fast, and nobody corrects it.
    for (phase, first) in [(0.0, 20.0), (3.0, 13.0), (45.0, 45.0)] {
        let mut net = with_ticker(phase, FrameSync::FreeRunning);
        let clock = net.clock_mut("ecu").unwrap();
        (clock.drift_ppm, clock.start_offset_s) = (Some(1e4), Some(ms(12.0)));
        every(&ticks(&net), (first - 12.0) / 1.01, 10.0 / 1.01, 0.0);
    }
}

#[test]
fn an_external_sync_is_that_of_the_grandmaster_or_of_true_time() {
    for grandmaster in [false, true] {
        let external = || FrameSync::ExternalSync { domain: None };
        let mut net = with_ticker(3.0, external());
        let mut cam = camera(4.0);
        cam.sync = external();
        net.mipi_channel(cam);
        net.clock_mut("ecu").unwrap().start_offset_s = Some(ms(-7.0));
        // The grandmaster's clock is 2 ms ahead, so its 3 ms come after 1 ms.
        net.clock_mut("gm").unwrap().start_offset_s = Some(ms(2.0));
        net.gptp.grandmaster = grandmaster.then(|| "gm".into());
        let ahead = if grandmaster { 2.0 } else { 0.0 };
        every(&ticks(&net), 3.0 - ahead, 10.0, 0.0);
        every(&frames(&net), 4.0 - ahead, 10.0, 1.0);
    }
}

#[test]
fn ticks_that_a_clock_jumps_over_are_left_out() {
    // The ECU's clock is 95 ms behind until gPTP sets it.
    let mut net = with_ticker(3.0, FrameSync::DomainClock { domain: None });
    net.clock_mut("ecu").unwrap().start_offset_s = Some(ms(-95.0));
    net.gptp.grandmaster = Some("gm".into());
    net.sim.duration_s = Seconds(2.0);
    let ticks = ticks(&net);
    let jumped = ticks
        .iter()
        .position(|t| (t % 10_000_000).abs_diff(3_000_000) < 1_000)
        .unwrap();
    let synced = &ticks[jumped..];
    assert!(synced.len() > 50, "{}", synced.len());
    for pair in synced.windows(2) {
        assert!((pair[1] - pair[0]).abs_diff(10_000_000) < 2_000, "{pair:?}");
    }
    // Not one after the other for what it missed: at most one tick was already due.
    for pair in ticks.windows(2) {
        assert!(pair[1] - pair[0] > 1_000_000, "{pair:?}");
    }
}

// ---- too busy ----

fn work(r: &RunSummary) -> &PipelineSummary {
    &r.pipelines[0]
}

#[test]
fn a_clock_that_jumps_does_not_cost_a_tick_that_is_still_to_come() {
    for behind in 90..100 {
        let mut net = with_ticker(3.0, FrameSync::DomainClock { domain: None });
        net.clock_mut("ecu").unwrap().start_offset_s = Some(ms(f64::from(-behind)));
        net.gptp.grandmaster = Some("gm".into());
        net.sim.duration_s = Seconds(1.0);
        for pair in ticks(&net).windows(2) {
            assert!(pair[1] - pair[0] < 10_002_000, "{behind}: {pair:?}");
        }
    }
}

#[test]
fn a_pipeline_takes_no_more_frames_than_it_may_have_at_once() {
    // A tick each 10 ms, 25 ms of work: at 0, 10, 20, 30, 40, 50 ms.
    for (most, started, done) in [
        (None, 6, 3),
        (Some(1), 2, 1),
        (Some(2), 4, 2),
        (Some(3), 6, 3),
    ] {
        let mut net = with_ticker(0.0, FrameSync::FreeRunning);
        net.pipelines[0].processing_delay = fixed(25.0);
        net.pipelines[0].max_in_flight = most;
        let (r, _) = run(&net);
        let p = work(&r);
        assert_eq!((p.triggered, p.emitted), (6, done), "{most:?}");
        assert_eq!(p.overrun_drops, 6 - started, "{most:?}");
    }
}

#[test]
fn a_receive_buffer_holds_the_frames_that_are_on_the_way_on_its_port() {
    // Two cameras on one port, whose frames overlap, or not.
    let drops = |cap: f64, phase: f64, port: &str| {
        let mut net = with_camera(|c| c.rx_fifo_bytes = Some(Bytes(cap)));
        let mut second = camera(phase);
        second.name = "cam2".into();
        second.port = port.into();
        second.rx_fifo_bytes = Some(Bytes(cap));
        net.mipi_channel(second);
        let (r, _) = run(&net);
        let of = |i: usize| {
            (
                r.mipi_channels[i].frames_received,
                r.mipi_channels[i].fifo_drops,
            )
        };
        (of(0), of(1))
    };
    assert_eq!(drops(999.0, 5.0, "csi0"), ((0, 6), (0, 5)));
    assert_eq!(drops(1000.0, 5.0, "csi0"), ((5, 0), (5, 0)));
    assert_eq!(drops(1000.0, 0.5, "csi0"), ((5, 0), (0, 5)));
    assert_eq!(drops(1999.0, 0.5, "csi0"), ((5, 0), (0, 5)));
    assert_eq!(drops(2000.0, 0.5, "csi0"), ((5, 0), (5, 0)));
    assert_eq!(drops(1000.0, 0.5, "csi1"), ((5, 0), (5, 0)));
}

#[test]
fn what_began_before_the_warm_up_ended_does_not_count() {
    for (warmup, received) in [(0.0, 5), (10.0, 4), (10.000_001, 3), (10.5, 3)] {
        let mut net = with_camera(|_| ());
        net.sim.warmup_s = ms(warmup);
        let (r, _) = run(&net);
        let cam = &r.mipi_channels[0];
        assert_eq!(cam.frames_received, received, "{warmup}");
        assert!((cam.mean_transfer_s - 1e-3).abs() < 1e-12);
    }
}

// ---- a station that stores what it gets ----

#[test]
fn a_station_keeps_what_fits_until_its_disk_has_it() {
    // Frames of 1000 bytes with their checksum; the disk takes one in 1 ms.
    let stored = |buffer_b: f64, at_us: &[u64]| {
        let mut net = lab();
        let ecu: &mut EcuPart = net.part_mut("ecu").unwrap();
        let stack = &mut ecu.ecu.station.stack;
        stack.rx_sink_rate_bps = Some(BitsPerSecond(8e6));
        stack.rx_sink_buffer_b = Some(Bytes(buffer_b));
        let mut sim = NetSim::new(net.to_spec().unwrap()).unwrap();
        for t in at_us {
            let mut bytes = vec![2, 0, 0, 0, 0, 9, 2, 0, 0, 0, 0, 8, 0x88, 0xb6];
            bytes.resize(996, 0);
            let packet = Packet::from_external(bytes, DEFAULT_WINDOW).into();
            sim.inject_external(t * 1000, "gm", "eth", packet, 0)
                .unwrap();
        }
        let r = sim.run();
        assert_eq!(r.storage_drops, at_us.len() as u64 - r.external_delivered);
        r.external_delivered
    };
    assert_eq!(stored(999.0, &[0]), 0);
    assert_eq!(stored(1000.0, &[0]), 1);
    assert_eq!(stored(1000.0, &[0, 999]), 1);
    assert_eq!(stored(1000.0, &[0, 1000]), 2);
    assert_eq!(stored(2000.0, &[0, 100]), 2);
    // 1900 bytes are left after 100 us, and 1000 after another 900.
    assert_eq!(stored(2000.0, &[0, 100, 999]), 2);
    assert_eq!(stored(2000.0, &[0, 100, 1000]), 3);
    assert_eq!(stored(2000.0, &[0, 5000, 5100]), 3);
}

// ---- what cannot be ----

#[test]
fn a_camera_that_cannot_be_is_refused() {
    let refused = |change: &dyn Fn(&mut MipiChannelSpec)| {
        let spec = with_camera(change).to_spec().unwrap();
        NetSim::new(spec).err()
    };
    type Change = fn(&mut MipiChannelSpec, f64);
    let positive: [(Change, &str); 3] = [
        (|c, v| c.lane_rate_bps = BitsPerSecond(v), "lane_rate_bps"),
        (|c, v| c.frame_rate_hz = Hertz(v), "frame_rate_hz"),
        (|c, v| c.bytes_per_frame = Bytes(v), "bytes_per_frame"),
    ];
    for (set, name) in positive {
        for v in [0.0, -1.0, f64::INFINITY, f64::NAN] {
            let e = refused(&|c| set(c, v)).unwrap_or_else(|| panic!("{name} {v}"));
            assert!(e.contains(name), "{e}");
        }
    }
    let others: [(Change, &[f64], &[f64]); 4] = [
        (
            |c, v| c.phase_s = Seconds(v),
            &[f64::INFINITY, f64::NAN],
            &[-1.0],
        ),
        (
            |c, v| c.active_fraction = v,
            &[-0.1, 1.1, f64::NAN],
            &[0.0, 1.0],
        ),
        (
            |c, v| c.rx_fifo_bytes = Some(Bytes(v)),
            &[-1.0, f64::INFINITY],
            &[0.0],
        ),
        (
            |c, v| c.drift_ppm = Some(v),
            &[-1e6, -2e6, f64::INFINITY, f64::NAN],
            &[-9e5, 1e5],
        ),
    ];
    for (i, (set, wrong, right)) in others.into_iter().enumerate() {
        for &v in wrong {
            assert!(refused(&|c| set(c, v)).is_some(), "{i}: {v}");
        }
        for &v in right {
            assert_eq!(refused(&|c| set(c, v)), None, "{i}: {v}");
        }
    }
    assert_eq!(refused(&|c| c.virtual_channel = 15), None);
    assert!(refused(&|c| c.virtual_channel = 16).is_some());
}

#[test]
fn a_disk_that_cannot_be_is_refused() {
    for (v, right) in [
        (0.0, true),
        (1.0, true),
        (-1.0, false),
        (f64::INFINITY, false),
    ] {
        for rate in [true, false] {
            let mut net = lab();
            let ecu: &mut EcuPart = net.part_mut("ecu").unwrap();
            let stack = &mut ecu.ecu.station.stack;
            if rate {
                stack.rx_sink_rate_bps = Some(BitsPerSecond(v));
            } else {
                stack.rx_sink_buffer_b = Some(Bytes(v));
            }
            let refused = NetSim::new(net.to_spec().unwrap()).err();
            assert_eq!(refused.is_none(), right, "{v} {rate} {refused:?}");
        }
    }
}

// ---- no power ----

/// What the pipeline starts and ends (ms) while its ECU is off from 21 to 41 ms.
fn with_power_cut(net: &mut Network, processor: bool) -> (RunSummary, Vec<(f64, f64)>) {
    let ecu: &mut EcuPart = net.part_mut("ecu").unwrap();
    ecu.ecu.station.processor = processor.then(Processor::default);
    let power = net.power_mut("ecu").unwrap();
    (power.off_at_s, power.on_again_at_s) = (Some(ms(21.0)), Some(ms(41.0)));
    let (r, obs) = run(net);
    let busy = history(&obs, "lab.pipelines[work].inFlight");
    let busy = busy.iter().map(|(t, n)| (*t as f64 * 1e-6, *n)).collect();
    (r, busy)
}

#[test]
fn a_station_without_power_works_on_nothing() {
    for processor in [false, true] {
        // A tick each 10 ms from 0, with 3 ms of work; that of 20 ms is cut off.
        let mut net = with_ticker(0.0, FrameSync::FreeRunning);
        net.pipelines[0].processing_delay = fixed(3.0);
        let (r, busy) = with_power_cut(&mut net, processor);
        let expected = [
            (3.0, 0.0),
            (10.0, 1.0),
            (13.0, 0.0),
            (20.0, 1.0),
            (21.0, 0.0),
            (50.0, 1.0),
        ];
        assert_eq!(busy, expected, "{processor}");
        assert_eq!((work(&r).triggered, work(&r).emitted), (4, 2));

        // The same for a run that a camera starts: at 1, 11, 21, 31, 41 ms.
        let mut net = with_camera(|c| c.phase_s = us(500.0));
        let mut on_frame = ticker(0.0, FrameSync::FreeRunning);
        on_frame.trigger = PipelineTrigger::MipiChannel {
            channel: "cam".into(),
        };
        on_frame.processing_delay = fixed(3.0);
        net.pipeline(on_frame);
        let (r, busy) = with_power_cut(&mut net, processor);
        let expected = [
            (1.5, 1.0),
            (4.5, 0.0),
            (11.5, 1.0),
            (14.5, 0.0),
            (41.5, 1.0),
            (44.5, 0.0),
        ];
        assert_eq!(busy, expected, "{processor}");
        assert_eq!((work(&r).triggered, work(&r).emitted), (3, 3));
    }
}

#[test]
fn a_station_that_had_no_power_forgot_its_last_input() {
    // The camera's frames come at 5, 15, ... 45 ms, and a tick at 9, 19, ... 49 ms.
    for (ecu, stale) in [("ecu", 1), ("gm", 0)] {
        for processor in [false, true] {
            let mut net = with_camera(|c| (c.phase_s, c.frame_rate_hz) = (ms(4.0), Hertz(20.0)));
            net.mipi_channels[0].active_fraction = 0.0;
            let mut tick = ticker(9.0, FrameSync::FreeRunning);
            tick.ecu = "ecu".into();
            let PipelineTrigger::Periodic {
                inputs,
                require_fresh_input,
                ..
            } = &mut tick.trigger
            else {
                unreachable!()
            };
            inputs.push(PipelineInput::MipiChannel {
                channel: "cam".into(),
            });
            *require_fresh_input = true;
            net.pipeline(tick);
            let station: &mut EcuPart = net.part_mut("ecu").unwrap();
            station.ecu.station.processor = processor.then(Processor::default);
            // One frame, at 5 ms; off from 6 to 8 ms, before the tick reads it.
            let power = net.power_mut(ecu).unwrap();
            (power.off_at_s, power.on_again_at_s) = (Some(ms(6.0)), Some(ms(8.0)));
            let (r, _) = run(&net);
            assert_eq!(work(&r).emitted, 1 - stale, "{ecu} {processor}");
        }
    }
}

#[test]
fn a_run_that_finds_no_room_does_not_count_as_under_way() {
    let mut net = with_ticker(0.0, FrameSync::FreeRunning);
    net.pipelines[0].processing_delay = fixed(25.0);
    net.pipelines[0].max_in_flight = Some(1);
    let runs = |net: &mut Network, memory_b: f64| {
        let ecu: &mut EcuPart = net.part_mut("ecu").unwrap();
        ecu.ecu.station.processor = Some(Processor {
            memory_b: Bytes(memory_b),
            workloads: vec![Workload {
                name: "work".into(),
                memory_b: Bytes(1000.0),
                ..Workload::default()
            }],
            ..Processor::default()
        });
        work(&run(net).0).overrun_drops
    };
    // Busy from 0 to 25 ms and from 30 ms on: four ticks too many. Without room it is never busy.
    assert_eq!(runs(&mut net, 1e6), 4);
    assert_eq!(runs(&mut net, 999.0), 0);
}
