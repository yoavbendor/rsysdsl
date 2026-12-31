//! The CPU and RAM of a station (`net::Processor`): receiving, the pipelines and sending share
//! them; and streams whose frames have different sizes.

use std::cell::RefCell;
use std::rc::Rc;

use sysml_net::capture::{CaptureRecord, CaptureSink, Direction};
use sysml_net::check::{check_all, Severity};
use sysml_net::control::{
    ApplyMode, ControlCommand, ControlRequest, ControlSession, PatchKind, PatchOp,
};
use sysml_net::net::text::parse;
use sysml_net::net::*;
use sysml_net::observe::Observer;
use sysml_net::sim::{
    simulate, simulate_with_capture, CaptureRequest, LiveSim, PipelineSummary, ProcessorSummary,
    RunSummary, StreamSummary,
};

/// `cam` sends `video` to `ecu`, which works on it and sends `result` to `act`.
fn text(processor: &str, rest: &str) -> String {
    format!(
        "net lab {{
  duration 1 s
  warmup 0 s
  gptp grandmaster cam
  sensor cam [eth: 1 Gbps]
  ecu ecu [eth: 1 Gbps] {{ {processor} }}
  actuator act [eth: 1 Gbps]
  bridge sw [a b c: 1 Gbps]
  link l1 cam.eth <-> sw.a
  link l2 ecu.eth <-> sw.b
  link l3 act.eth <-> sw.c
  {rest}
}}"
    )
}

const VIDEO: &str = "stream video cam.eth -> ecu.eth { bytes 1000; period 10 ms; phase 1 ms }
  stream result ecu.eth -> act.eth { bytes 500 }
  pipeline detect on ecu in video emit result proc 2 ms";

fn lab(processor: &str, rest: &str) -> Network {
    let text = text(processor, rest);
    parse(&text).unwrap_or_else(|e| panic!("{e}\n{text}"))
}

fn run(net: &Network) -> (RunSummary, Observer) {
    let spec = net.to_spec().unwrap();
    assert_eq!(spec.warnings, Vec::<String>::new());
    simulate(spec).unwrap()
}

fn ecu(net: &mut Network) -> &mut Processor {
    let ecu: &mut Ecu = net.part_mut("ecu").unwrap();
    ecu.station.processor.as_mut().unwrap()
}

fn cpu(r: &RunSummary) -> &ProcessorSummary {
    let [cpu] = &r.processors[..] else {
        panic!("{:?}", r.processors);
    };
    assert_eq!((&*cpu.path, &*cpu.node), ("lab.ecu.processor", "ecu"));
    cpu
}

fn stream<'a>(r: &'a RunSummary, name: &str) -> &'a StreamSummary {
    r.streams.iter().find(|s| s.name == name).unwrap()
}

fn pipeline<'a>(r: &'a RunSummary, name: &str) -> &'a PipelineSummary {
    r.pipelines.iter().find(|p| p.name == name).unwrap()
}

/// `(done, CPU time in s, longest wait in s)` of a kind of work.
fn work(r: &RunSummary, kind: &str) -> (u64, f64, f64) {
    let task = cpu(r).tasks.iter().find(|t| t.kind == kind);
    task.map_or((0, 0.0, 0.0), |t| (t.done, t.cpu_s, t.wait_max_s))
}

fn history(obs: &Observer, path: &str) -> Vec<(f64, f64)> {
    let path = format!("lab.ecu.processor.{path}");
    let h = obs.history(&path).unwrap_or_else(|| panic!("no {path}"));
    h.iter().map(|&(t, v)| (t as f64 * 1e-9, v)).collect()
}

fn last(obs: &Observer, path: &str) -> f64 {
    history(obs, path).last().unwrap().1
}

fn near(a: f64, b: f64) {
    assert!((a - b).abs() <= 2e-9 + b.abs() * 1e-9, "{a} instead of {b}");
}

// ---- the time everything takes ----

/// A frame comes in, is worked on, and its result goes out: each step takes the CPU its time.
#[test]
fn a_frame_takes_the_cpu_for_receiving_processing_and_sending() {
    let quick = lab("processor receive 1 ns send 1 ns", VIDEO);
    let slow = lab("processor receive 30 us send 70 us", VIDEO);
    let ((a, _), (b, obs)) = (run(&quick), run(&slow));
    // 1000 B go in one Ethernet frame: 0.03 ms to receive, 2 ms to process, 0.07 ms to send.
    let e2e = |r| stream(r, "result").e2e_max_s.unwrap();
    near(e2e(&b) - e2e(&a), 30e-6 + 70e-6 - 2e-9);
    assert_eq!(work(&b, "receive").0, 100);
    near(work(&b, "receive").1, 100.0 * 30e-6);
    near(work(&b, "pipeline").1, 100.0 * 2e-3);
    near(work(&b, "send").1, 100.0 * 70e-6);
    let c = cpu(&b);
    assert_eq!(c.cores, 1);
    near(c.utilization, 0.21);
    near(c.expected_load, 0.21);
    assert_eq!((c.max_queue, c.interrupted), (0, 0));
    // Never two things at once.
    assert!(history(&obs, "busyCores").iter().all(|x| x.1 <= 1.0));
    near(pipeline(&b, "detect").max_processing_s.unwrap(), 2e-3);
}

#[test]
fn copying_and_the_size_of_the_input_take_cpu_time() {
    let copy = lab(
        "processor receive 1 us send 1 us copy 8 Mbps",
        "stream video cam.eth -> ecu.eth { bytes 1000; period 100 ms; phase 1 ms }
  stream result ecu.eth -> act.eth { bytes 500 }
  pipeline detect on ecu in video emit result proc 2 ms rate 80 Mbps",
    );
    let (r, _) = run(&copy);
    // 1 MB/s: 1 us per byte of the Ethernet frame, header (14 + 4 + 4), IP and UDP (28) included.
    near(work(&r, "receive").1, 10.0 * (1e-6 + 1050e-6));
    near(work(&r, "send").1, 10.0 * (1e-6 + 550e-6));
    // 10 MB/s: 1000 B take 0.1 ms.
    near(work(&r, "pipeline").1, 10.0 * 2.1e-3);
    near(cpu(&r).expected_load, 0.01 * (1.051 + 0.551 + 2.1));
}

/// A frame of several Ethernet frames costs each of them.
#[test]
fn every_ethernet_frame_is_received_and_sent_on_its_own() {
    let rest = "stream video cam.eth -> ecu.eth { bytes 14000; period 10 ms; phase 1 ms; pattern single_burst }
  stream result ecu.eth -> act.eth { bytes 2800; pattern single_burst }
  pipeline detect on ecu in video emit result proc 1 ms";
    let (r, _) = run(&lab("processor receive 5 us send 7 us", rest));
    let (received, cpu_s, _) = work(&r, "receive");
    assert_eq!((received, work(&r, "send").0), (1000, 200));
    near(cpu_s, 1000.0 * 5e-6);
    assert_eq!(pipeline(&r, "detect").emitted, 100);
}

/// The expected load counts what the run takes: every Ethernet frame by its size, the mean of
/// a range, only every n-th input of a pipeline, and what other ECUs work out first.
#[test]
fn the_expected_load_is_that_of_the_run() {
    let load = |net: &Network| {
        let (r, _) = run(net);
        let c = cpu(&r);
        let off = (c.utilization - c.expected_load).abs() / c.utilization;
        assert!(off < 0.03, "{} is not {}", c.expected_load, c.utilization);
        c.expected_load
    };
    let parts = "stream video cam.eth -> ecu.eth { bytes 14000; period 10 ms; phase 1 ms }";
    let of = "processor receive 5 us copy 800 Mbps";
    // Ten frames of 1450 B at 100 MB/s, 100 times a second.
    near(load(&lab(of, parts)), 1000.0 * (5e-6 + 14.5e-6));
    let range = parts.replace("bytes 14000", "bytes 2000 to 14000; pattern single_burst");
    // The mean is 8000 B of 14000 B, the largest in ten frames.
    let (r, _) = run(&lab("processor receive 50 us", &range));
    near(cpu(&r).expected_load, 1000.0 * 50e-6 * 8.0 / 14.0);

    let mut third = lab("processor receive 1 us send 1 us", VIDEO);
    third.pipelines[0].decimation = 4;
    near(load(&third), 100.0 * (1e-6 + (2e-3 + 1e-6) / 4.0));

    // `act` works on what it gets, and `ecu` on what comes from there.
    let chain = "ecu one [eth: 1 Gbps]
  bridge sw2 [a b: 1 Gbps]
  link l4 sw2.a <-> act.eth2
  link l5 sw2.b <-> one.eth
  stream back one.eth -> ecu.eth { bytes 1000 }
  stream video cam.eth -> one.eth { bytes 1000; period 10 ms; phase 1 ms }
  pipeline far on one in video emit back proc 1 ms
  pipeline near on ecu in back proc 3 ms";
    let chain = text("processor receive 1 us", chain)
        .replace("bridge sw2 [a b: 1 Gbps]", "")
        .replace("link l4 sw2.a <-> act.eth2", "")
        .replace("link l5 sw2.b <-> one.eth", "link l4 one.eth <-> sw.d")
        .replace("[a b c:", "[a b c d:");
    near(load(&parse(&chain).unwrap()), 100.0 * (1e-6 + 3e-3));

    // Of two cameras on wires, the one that the pipeline looks at.
    let wired = "sensor left [eth: 1 Gbps]
  sensor right [eth: 1 Gbps]
  link l4 left.eth <-> sw.d
  link l5 right.eth <-> sw.e
  mipi other from left to ecu.csi0 fps 10 bytes 1000 transfer 1 ms fifo 4
  mipi front from right to ecu.csi1 fps 50 bytes 800000 transfer 1 ms fifo 4
  pipeline detect on ecu in front proc 1 ms rate 6400 Mbps";
    let wired = text("processor", wired).replace("[a b c:", "[a b c d e:");
    near(load(&parse(&wired).unwrap()), 50.0 * (1e-3 + 1e-3));
}

/// Only work that was done is listed, and work that goes on at the end counts until then.
#[test]
fn the_summary_ends_with_the_run() {
    let rest = "stream video cam.eth -> ecu.eth { bytes 1000; period 2 s; phase 400 ms }
  pipeline detect on ecu in video proc 5 s";
    let (r, _) = run(&lab("processor receive 1 us", rest));
    let kinds: Vec<&str> = cpu(&r).tasks.iter().map(|t| &*t.kind).collect();
    assert_eq!(kinds, ["receive"]);
    assert!((cpu(&r).utilization - 0.6).abs() < 1e-3, "{:?}", cpu(&r));
}

// ---- what waits for what ----

/// Two pipelines that start together: one core does one after the other, two cores do both.
#[test]
fn pipelines_share_the_cores() {
    let rest = "stream video cam.eth -> ecu.eth { bytes 1000; period 10 ms; phase 1 ms }
  stream result ecu.eth -> act.eth { bytes 500 }
  stream other ecu.eth -> act.eth { bytes 500 }
  pipeline first on ecu in video emit result proc 3 ms
  pipeline second on ecu in video emit other proc 2 ms";
    let took = |cores: u32| {
        let of_cores = format!("processor cores {cores} receive 1 us send 1 ns");
        let (r, obs) = run(&lab(&of_cores, rest));
        let busiest = history(&obs, "busyCores").iter().map(|x| x.1 as u32).max();
        assert_eq!(busiest, Some(cores));
        near(cpu(&r).utilization * f64::from(cores), 0.5 + 0.0001 + 2e-7);
        let max = |name| pipeline(&r, name).max_processing_s.unwrap();
        (max("first"), max("second"), cpu(&r).max_queue)
    };
    let (first, second, waiting) = took(1);
    near(first, 3e-3);
    assert!((second - 5e-3).abs() < 1e-8, "{second}");
    assert_eq!(waiting, 1);
    let (first, second, waiting) = took(2);
    near(first, 3e-3);
    near(second, 2e-3);
    assert_eq!(waiting, 0);
}

#[test]
fn a_run_of_higher_priority_interrupts_one_of_lower() {
    let rest = |urgent: &str| {
        format!(
            "stream video cam.eth -> ecu.eth {{ bytes 1000; period 100 ms; phase 1 ms }}
  stream alarm cam.eth -> ecu.eth {{ bytes 100; period 100 ms; phase 5 ms }}
  stream result ecu.eth -> act.eth {{ bytes 500 }}
  stream stop ecu.eth -> act.eth {{ bytes 100 }}
  pipeline detect on ecu in video emit result proc 20 ms
  pipeline brake on ecu in alarm emit stop proc 1 ms {urgent}"
        )
    };
    let took = |urgent: &str| {
        let (r, _) = run(&lab("processor receive 1 us send 1 us", &rest(urgent)));
        let max = |name| pipeline(&r, name).max_processing_s.unwrap();
        (max("detect"), max("brake"), cpu(&r).interrupted)
    };
    let (detect, brake, interrupted) = took("");
    // `alarm` comes while `detect` runs: receiving it interrupts, the pipeline waits its turn.
    near(detect, 20e-3 + 1e-6);
    assert!(brake > 16e-3, "{brake}");
    assert_eq!(interrupted, 10);
    let (detect, brake, interrupted) = took("priority 1");
    // The interrupted run goes on where it stopped: it takes as much longer as the others took.
    near(brake, 1e-3);
    near(detect, 21e-3 + 2e-6);
    assert_eq!(interrupted, 10);
}

/// Work waits until it starts for the first time; what interrupts it later is not counted.
#[test]
fn the_summary_says_how_long_work_waited_and_how_often_it_was_interrupted() {
    let waits = |r: &RunSummary| {
        let tasks = &cpu(r).tasks;
        let runs = tasks.iter().find(|t| t.kind == "pipeline").unwrap();
        (runs.wait_mean_s, runs.wait_max_s)
    };
    let rest = "stream video cam.eth -> ecu.eth { bytes 1000; period 10 ms; phase 1 ms }
  pipeline first on ecu in video proc 3 ms
  pipeline second on ecu in video proc 2 ms";
    let (r, _) = run(&lab("processor receive 1 us", rest));
    near(waits(&r).0, 1.5e-3);
    near(waits(&r).1, 3e-3);
    assert_eq!(cpu(&r).interrupted, 0);

    // Two frames that no pipeline uses come during each run.
    let rest = "stream video cam.eth -> ecu.eth { bytes 1000; period 100 ms; phase 1 ms }
  stream alarm cam.eth -> ecu.eth { bytes 100; period 10 ms; phase 5 ms }
  pipeline detect on ecu in video proc 20 ms";
    let (r, _) = run(&lab("processor receive 1 us", rest));
    assert_eq!(cpu(&r).interrupted, 20);
    assert_eq!(waits(&r), (0.0, 0.0));
    near(work(&r, "pipeline").1, 10.0 * 20e-3);
}

/// Of two runs that are interrupted, the one that came first goes on first.
#[test]
fn an_interrupted_run_keeps_its_place() {
    let rest = "stream video cam.eth -> ecu.eth { bytes 1000; period 100 ms; phase 1 ms }
  stream more cam.eth -> ecu.eth { bytes 1000; period 100 ms; phase 2 ms }
  stream result ecu.eth -> act.eth { bytes 500 }
  stream other ecu.eth -> act.eth { bytes 500 }
  pipeline first on ecu in video emit result proc 5 ms
  pipeline second on ecu in more emit other proc 5 ms";
    let (r, _) = run(&lab("processor receive 1 us send 1 us", rest));
    near(pipeline(&r, "first").max_processing_s.unwrap(), 5e-3 + 1e-6);
    let second = pipeline(&r, "second").max_processing_s.unwrap();
    assert!((9e-3..9.01e-3).contains(&second), "{second}");
}

/// A CPU that is asked for more than it has gets further and further behind.
#[test]
fn too_much_work_piles_up_and_the_check_says_so() {
    let rest = VIDEO.replace("proc 2 ms", "proc 12 ms");
    let net = lab("processor", &rest);
    let (r, _) = run(&net);
    assert!(cpu(&r).max_queue > 10, "{:?}", cpu(&r));
    assert!(cpu(&r).utilization > 0.99);
    assert!(pipeline(&r, "detect").max_processing_s.unwrap() > 0.1);
    let of = |net: &Network| {
        let (findings, _) = check_all(&net.to_spec().unwrap());
        let mut all = findings.into_iter();
        all.find(|f| f.check == "processor_overload")
    };
    let found = of(&net).unwrap();
    assert_eq!(found.severity, Severity::Error);
    assert_eq!(found.elements, ["lab.ecu"]);
    assert!(
        found.message.contains("120 % of its CPU"),
        "{}",
        found.message
    );
    assert_eq!(found.allowed, None);
    let near_full = lab("processor", &VIDEO.replace("proc 2 ms", "proc 8 ms"));
    assert_eq!(of(&near_full).unwrap().severity, Severity::Warning);
    assert!(of(&lab("processor", VIDEO)).is_none());
    // Two cores have the time; and what is accepted stays in the report, with its reason.
    assert!(of(&lab("processor cores 2", &rest)).is_none());
    let allowed = lab("processor; allow \"processor_overload:a test\"", &rest);
    assert_eq!(of(&allowed).unwrap().allowed.as_deref(), Some("a test"));
}

/// Two legs, a clock on each: a pipeline works at the rate that its clock gives it.
#[test]
fn an_ecu_with_two_clocks_runs_a_pipeline_on_each() {
    let clocks = |a: f64, b: f64| {
        let mut net = parse(
            "net lab {
  duration 4 s
  warmup 1 s
  gptp grandmaster gps
  sync_domain mono domain 1 gm safety
  sensor gps [eth: 1 Gbps]
  sensor safety [eth: 1 Gbps]
  ecu ecu [eth, eth1: 1 Gbps] { processor cores 1 receive 5 us send 5 us }
  bridge swa [a b: 1 Gbps]
  bridge swb [a b: 1 Gbps]
  link l1 gps.eth <-> swa.a
  link l2 ecu.eth <-> swa.b
  link l3 safety.eth <-> swb.a
  link l4 ecu.eth1 <-> swb.b
  stream one ecu.eth -> gps.eth { bytes 500 }
  stream two ecu.eth1 -> safety.eth { bytes 500 }
  pipeline onGps on ecu emit one proc 1 ms fps 100 sync_domain gptp
  pipeline onMono on ecu emit two proc 1 ms fps 100 sync_domain mono
}",
        )
        .unwrap();
        for (name, ppm) in [("gps", a), ("safety", b)] {
            net.part_mut::<Sensor>(name)
                .unwrap()
                .station
                .clock
                .drift_ppm = Some(ppm);
        }
        let logger: &mut Ecu = net.part_mut("ecu").unwrap();
        logger.station.other_clocks = vec![PortClock {
            name: "clock1".into(),
            port: "eth1".into(),
            clock: PtpClock::default(),
        }];
        run(&net).0
    };
    let together = clocks(0.0, 0.0);
    let apart = clocks(0.0, -100.0);
    for r in [&together, &apart] {
        for name in ["onGps", "onMono"] {
            assert!(pipeline(r, name).emitted >= 300, "{:?}", r.pipelines);
        }
    }
    // One core: started together, one waits for the other. A clock that is 0.1 ms per second
    // slow moves its runs along the other's.
    let slowest = |r: &RunSummary| {
        let max = |name| pipeline(r, name).max_processing_s.unwrap();
        max("onGps").max(max("onMono"))
    };
    assert!(slowest(&together) > 1.8e-3, "{:?}", together.pipelines);
    let mean = |r: &RunSummary| {
        let of = |name| pipeline(r, name).mean_processing_s;
        of("onGps") + of("onMono")
    };
    assert!(mean(&apart) < mean(&together) - 0.05e-3);
}

// ---- RAM ----

/// What is in the RAM when, for one frame: received, worked on, sent; then nothing is left.
#[test]
fn a_frame_and_its_result_take_ram_until_they_are_used_and_sent() {
    let rest = "stream video cam.eth -> ecu.eth { bytes 1000; period 2 s; phase 1 ms }
  stream result ecu.eth -> act.eth { bytes 500 }
  pipeline detect on ecu in video emit result proc 2 ms memory 100000";
    let (r, obs) = run(&lab("processor receive 30 us send 70 us", rest));
    // On the wire 50 B more: Ethernet, VLAN, IP, UDP.
    let values: Vec<f64> = history(&obs, "memoryUsed").iter().map(|x| x.1).collect();
    assert_eq!(values, [0.0, 1050.0, 101_000.0, 550.0, 0.0]);
    let times: Vec<f64> = history(&obs, "memoryUsed").iter().map(|x| x.0).collect();
    near(times[2] - times[1], 30e-6);
    near(times[3] - times[2], 2e-3);
    // Its CPU time, then the time on the wire.
    let sent = times[4] - times[3];
    assert!((74e-6..75e-6).contains(&sent), "{sent}");
    assert_eq!(cpu(&r).max_memory_b, 101_000);
    assert_eq!(cpu(&r).memory_b, 64 << 20);
}

/// The packets of a frame stay in the RAM until the last one is there.
#[test]
fn a_frame_in_parts_takes_ram_until_it_is_whole() {
    let rest = "stream video cam.eth -> ecu.eth { bytes 14000; period 100 ms; phase 1 ms; pattern single_burst }";
    let (r, obs) = run(&lab("processor receive 1 us", rest));
    assert_eq!(cpu(&r).max_memory_b, 10 * 1450);
    assert_eq!(last(&obs, "memoryUsed"), 0.0);
}

#[test]
fn a_received_frame_without_room_is_lost() {
    // The CPU takes 100 us per Ethernet frame; they come every 12 us, 1450 B each.
    let rest = "stream video cam.eth -> ecu.eth { bytes 14000; period 100 ms; phase 1 ms; pattern single_burst }";
    let lost = |memory: u32| {
        let (r, obs) = run(&lab(
            &format!("processor memory {memory} receive 100 us"),
            rest,
        ));
        assert_eq!(last(&obs, "memoryUsed"), 0.0);
        assert!(cpu(&r).max_memory_b <= u64::from(memory));
        assert_eq!(last(&obs, "lost") as u64, cpu(&r).lost_received);
        let warned = r.warnings.iter().any(|w| {
            w.starts_with("lab.ecu.processor: no room in the RAM for")
                && w.ends_with("received Ethernet frames")
        });
        assert_eq!(warned, cpu(&r).lost_received > 0, "{:?}", r.warnings);
        (cpu(&r).lost_received, stream(&r, "video").frames_lost)
    };
    assert_eq!(lost(20_000), (0, 0));
    let (packets, frames) = lost(8_000);
    // One lost packet costs the whole frame.
    assert!(packets >= 10, "{packets}");
    assert_eq!(frames, 10);
}

#[test]
fn a_run_without_room_does_not_start() {
    let rest = "stream video cam.eth -> ecu.eth { bytes 1000; period 10 ms; phase 1 ms }
  stream result ecu.eth -> act.eth { bytes 500 }
  pipeline detect on ecu in video emit result proc 15 ms memory 100000 inflight 3";
    let of = |memory: u32| {
        let (r, obs) = run(&lab(&format!("processor cores 2 memory {memory}"), rest));
        let p = pipeline(&r, "detect").clone();
        let path = "lab.pipelines[detect].inFlight";
        assert!(obs.history(path).unwrap().iter().all(|x| x.1 <= 2.0));
        (p.triggered, p.emitted, cpu(&r).lost_runs)
    };
    assert_eq!(of(250_000), (100, 99, 0));
    // Room for one: every second frame finds the one before still there.
    let (triggered, emitted, lost) = of(150_000);
    assert_eq!((triggered, lost), (100, 50));
    assert!((49..=50).contains(&emitted), "{emitted}");
}

/// The results take RAM until the NIC has sent them: behind a slow link they fill it.
#[test]
fn a_result_without_room_is_lost() {
    let rest = |rate: &str| {
        format!(
            "stream video cam.eth -> ecu.eth {{ bytes 1000; period 10 ms; phase 1 ms }}
  stream result ecu.eth -> act.eth {{ bytes 14000; pattern single_burst }}
  pipeline detect on ecu in video emit result proc 1 ms
  // {rate}"
        )
    };
    let of = |shaper: &str| {
        let processor = format!("processor memory 60000; {shaper}");
        let (r, obs) = run(&lab(&processor, &rest(shaper)));
        (cpu(&r).lost_outputs, stream(&r, "result").frames_lost, obs)
    };
    let (outputs, frames, obs) = of("");
    assert_eq!((outputs, frames), (0, 0));
    assert_eq!(last(&obs, "memoryUsed"), 0.0);
    // 11.6 Mbit/s of results, and 5 Mbit/s to send them.
    let (outputs, frames, obs) = of("shaper 5 Mbps");
    assert!((40..70).contains(&outputs), "{outputs}");
    assert_eq!(frames, outputs);
    assert!(last(&obs, "memoryUsed") > 30_000.0);
}

/// A result for a group behind two ports leaves by both, each time from the RAM.
#[test]
fn a_copy_for_each_port_takes_ram() {
    let text = "net lab {
  duration 0.1 s
  warmup 0 s
  gptp grandmaster cam
  sensor cam [eth: 1 Gbps]
  ecu ecu [eth, left, right: 1 Gbps] { processor receive 1 us send 1 us }
  actuator a [eth: 1 Gbps]
  actuator b [eth: 1 Gbps]
  link l1 cam.eth <-> ecu.eth
  link l2 ecu.left <-> a.eth
  link l3 ecu.right <-> b.eth
  stream video cam.eth -> ecu.eth { bytes 100; period 10 ms; phase 1 ms }
  stream one ecu.left -> a.eth { bytes 1000; group \"g\" }
  stream two ecu.right -> b.eth { bytes 1000; group \"g\" }
  pipeline detect on ecu in video emit one proc 1 ms
}";
    let (r, obs) = run(&parse(text).unwrap_or_else(|e| panic!("{e}")));
    assert!(["one", "two"]
        .iter()
        .all(|s| stream(&r, s).frames_delivered == 10));
    assert_eq!(cpu(&r).max_memory_b, 2 * 1050);
    assert_eq!(last(&obs, "memoryUsed"), 0.0);
    // A frame in, a run, and a copy out for each port, every 10 ms.
    near(cpu(&r).expected_load, 100.0 * (1e-6 + 1e-3 + 2e-6));
}

/// A result that is dropped at the full queue of its NIC gives its RAM back.
#[test]
fn what_the_nic_drops_leaves_the_ram() {
    let rest = "stream video cam.eth -> ecu.eth { bytes 1000; period 20 ms; phase 1 ms }
  stream result ecu.eth -> act.eth { bytes 14000; pattern single_burst }
  pipeline detect on ecu in video emit result proc 1 ms";
    let (r, obs) = run(&lab("processor; queue_capacity 5000; shaper 50 Mbps", rest));
    assert_eq!(cpu(&r).lost_outputs, 0);
    assert!(stream(&r, "result").frames_lost > 40);
    assert_eq!(last(&obs, "memoryUsed"), 0.0);
}

/// A pipeline that works at its own rate looks at the newest input, which stays until then.
#[test]
fn a_periodic_pipeline_keeps_its_newest_input() {
    let rest = "stream video cam.eth -> ecu.eth { bytes 1000; period 10 ms; phase 1 ms }
  stream result ecu.eth -> act.eth { bytes 500 }
  pipeline fuse on ecu in video emit result proc 2 ms fps 50 memory 5000 rate 8 Mbps";
    let (r, obs) = run(&lab("processor", rest));
    let p = pipeline(&r, "fuse");
    assert!((49..=50).contains(&p.emitted), "{p:?}");
    // 1000 B at 1 MB/s next to its 2 ms; a frame that comes meanwhile is received first.
    near(p.max_processing_s.unwrap(), 3e-3 + 5e-6);
    // The input and the run; the input alone; never two inputs.
    assert!(cpu(&r).max_memory_b <= 1000 + 5000 + 1050);
    let used = history(&obs, "memoryUsed");
    let before_the_end = used.iter().take_while(|x| x.0 < 0.99).last();
    assert_eq!(before_the_end.unwrap().1, 1000.0);
}

/// Of a frame that starts one pipeline and is the input of another, the run takes its copy first.
#[test]
fn an_input_without_room_is_not_kept() {
    let rest = "stream video cam.eth -> ecu.eth { bytes 1000; period 10 ms; phase 1 ms }
  stream result ecu.eth -> act.eth { bytes 500 }
  pipeline detect on ecu in video proc 1 ms memory 1500
  pipeline fuse on ecu in video emit result proc 1 ms fps 50";
    let of = |memory: u32| {
        let (r, _) = run(&lab(&format!("processor memory {memory}"), rest));
        assert_eq!(cpu(&r).lost_runs, 0);
        cpu(&r).lost_inputs
    };
    assert_eq!((of(3500), of(3400)), (0, 100));
}

#[test]
fn a_power_failure_empties_the_ram_and_ends_the_work() {
    let rest = "stream video cam.eth -> ecu.eth { bytes 1000; period 10 ms; phase 1 ms }
  stream result ecu.eth -> act.eth { bytes 500 }
  pipeline detect on ecu in video emit result proc 25 ms memory 100000
  pipeline fuse on ecu in video proc 1 ms fps 50 memory 1000";
    let mut net = lab("processor cores 4", rest);
    let power = net.power_mut("ecu").unwrap();
    power.off_at_s = Some(Seconds(0.5));
    power.on_again_at_s = Some(Seconds(0.7));
    let (r, obs) = run(&net);
    let used = history(&obs, "memoryUsed");
    let off = |x: &&(f64, f64)| (0.5..0.7).contains(&x.0);
    assert!(used.iter().filter(off).all(|x| x.1 == 0.0), "{used:?}");
    let busy = history(&obs, "busyCores");
    assert!(busy.iter().filter(off).all(|x| x.1 == 0.0), "{busy:?}");
    // It worked before, and works again.
    assert!(used.iter().any(|x| x.0 < 0.5 && x.1 > 3e5));
    assert!(used.iter().any(|x| x.0 > 0.7 && x.1 > 3e5));
    let p = pipeline(&r, "detect");
    assert!((70..80).contains(&p.emitted), "{p:?}");
    let flight = obs.history("lab.pipelines[detect].inFlight").unwrap();
    assert!(flight.iter().all(|x| x.1 <= 3.0), "{flight:?}");
}

/// What the CPU did until the power failed is in the summary.
#[test]
fn a_run_that_a_power_failure_ends_took_cpu_time() {
    let rest = "stream video cam.eth -> ecu.eth { bytes 1000; period 100 ms; phase 1 ms }
  pipeline detect on ecu in video proc 40 ms";
    let mut net = lab("processor receive 1 ns", rest);
    net.power_mut("ecu").unwrap().off_at_s = Some(Seconds(0.32));
    let (r, obs) = run(&net);
    let busy = history(&obs, "busyCores");
    let start = busy.iter().rfind(|x| x.1 == 1.0).unwrap().0;
    assert!((0.301..0.302).contains(&start), "{start}");
    let (done, took, _) = work(&r, "pipeline");
    assert_eq!(done, 3);
    near(took, 3.0 * 40e-3 + 0.32 - start);
}

// ---- frames of different sizes ----

const RANGE: &str =
    "stream video cam.eth -> ecu.eth { bytes 2000 to 9000; period 1 ms; phase 1 ms }
  stream result ecu.eth -> act.eth { bytes 100 to 1400 }
  pipeline detect on ecu in video emit result proc 100 us";

fn sizes(obs: &Observer, stream: &str) -> Vec<f64> {
    let path = format!("lab.{stream}.frameSize");
    let h = obs.history(&path).unwrap_or_else(|| panic!("no {path}"));
    h.iter().map(|x| x.1).filter(|b| *b > 0.0).collect()
}

#[test]
fn every_frame_has_a_size_of_its_own_within_the_range() {
    let mut net = lab("processor", RANGE);
    let (r, obs) = run(&net);
    for (name, min, max) in [("video", 2000.0, 9000.0), ("result", 100.0, 1400.0)] {
        let sizes = sizes(&obs, name);
        assert!(sizes.len() > 950, "{}", sizes.len());
        assert!(sizes.iter().all(|&b| (min..=max).contains(&b)));
        // The whole range, evenly: its ends are reached and its middle is the mean.
        let range = max - min;
        let mean = sizes.iter().sum::<f64>() / sizes.len() as f64;
        assert!((mean - (min + max) / 2.0).abs() < range * 0.05, "{mean}");
        let near_an_end = |at: f64| sizes.iter().any(|b| (b - at).abs() < range * 0.01);
        assert!(near_an_end(min) && near_an_end(max));
        assert_eq!(stream(&r, name).frames_lost, 0);
    }
    // The same in every run; another seed has others.
    assert_eq!(sizes(&run(&net).1, "video"), sizes(&obs, "video"));
    net.sim.seed += 1;
    assert_ne!(sizes(&run(&net).1, "video"), sizes(&obs, "video"));
}

/// Both ends of the smallest range are drawn.
#[test]
fn a_range_of_two_sizes_has_both() {
    let rest = "stream video cam.eth -> ecu.eth { bytes 100 to 101; period 10 ms }";
    let sizes = sizes(&run(&lab("", rest)).1, "video");
    let of = |b: f64| sizes.iter().filter(|x| **x == b).count();
    assert!(of(100.0) > 10 && of(101.0) > 10);
    assert_eq!(of(100.0) + of(101.0), sizes.len());
}

/// The sizes of a stream's frames do not depend on what else is in the network.
#[test]
fn other_streams_do_not_change_the_sizes() {
    let net = lab("", RANGE);
    let more = "stream extra act.eth -> cam.eth { bytes 50 to 3000; period 3 ms }";
    let bigger = lab("processor cores 3", &format!("{more}\n{RANGE}"));
    let of = |net| {
        let (_, obs) = run(net);
        (sizes(&obs, "video"), sizes(&obs, "result"))
    };
    let (a, b) = (of(&net), of(&bigger));
    assert_eq!(a.0, b.0);
    let n = a.1.len().min(b.1.len());
    assert_eq!(a.1[..n], b.1[..n]);
}

/// What the capture has on the wire is what the state says.
#[test]
fn the_packets_have_the_size_of_their_frame() {
    struct Sent(Rc<RefCell<Vec<(u64, usize)>>>);
    impl CaptureSink for Sent {
        fn record(&mut self, r: &CaptureRecord) -> std::io::Result<()> {
            if r.direction == Direction::Egress {
                self.0
                    .borrow_mut()
                    .push((r.time.0, r.packet.original_len() as usize));
            }
            Ok(())
        }
    }
    let rest = "stream video cam.eth -> ecu.eth { bytes 200 to 1300; period 10 ms; phase 1 ms }";
    let mut net = lab("processor", rest);
    net.gptp.grandmaster = None;
    let sent = Rc::new(RefCell::new(Vec::new()));
    let capture = CaptureRequest {
        ports: vec!["lab.cam.eth".into()],
        sink: Box::new(Sent(sent.clone())),
    };
    let (_, obs, _) = simulate_with_capture(net.to_spec().unwrap(), None, Some(capture)).unwrap();
    // Without the FCS: 14 + 4 + 28 B of headers.
    let sent: Vec<f64> = sent.borrow().iter().map(|x| x.1 as f64 - 46.0).collect();
    // The other frames are gPTP's.
    let sent: Vec<f64> = sent.into_iter().filter(|b| *b >= 200.0).collect();
    let sizes = sizes(&obs, "video");
    let n = sizes.len().min(sent.len());
    assert!(n >= 99, "{n}");
    assert_eq!(sent[..n], sizes[..n]);
}

/// All listeners of a group get the same frame, and the talker builds and holds it once.
#[test]
fn a_group_gets_one_frame_of_one_size() {
    let rest = "stream v1 ecu.eth -> cam.eth { bytes 2000 to 9000; period 10 ms; group \"g\" }
  stream v2 ecu.eth -> act.eth { bytes 2000 to 9000; period 10 ms; group \"g\" }";
    let (r, obs) = run(&lab("processor receive 1 us send 10 us", rest));
    let sizes = sizes(&obs, "v1");
    assert_eq!(sizes.len() as u64, stream(&r, "v1").frames_released);
    let packets: f64 = sizes.iter().map(|b| (b / 1400.0).ceil()).sum();
    assert_eq!(work(&r, "send").0 as f64, packets);
    assert!(cpu(&r).max_memory_b < 9500);
    assert_eq!(last(&obs, "memoryUsed"), 0.0);
    for name in ["v1", "v2"] {
        assert_eq!(stream(&r, name).frames_lost, 0);
        assert!(stream(&r, name).frames_delivered >= 99);
    }
}

#[test]
fn the_smallest_and_the_largest_size_go_together() {
    let of = |f: fn(&mut Stream)| {
        let mut net = lab("processor", RANGE);
        f(&mut net.streams[0]);
        net.to_spec().unwrap().warnings
    };
    let why = |w: Vec<String>| {
        assert!(w[0].starts_with("lab.video: ") && w[0].ends_with("; stream not simulated"));
        w[0]["lab.video: ".len()..w[0].len() - "; stream not simulated".len()].to_string()
    };
    assert_eq!(of(|_| ()), Vec::<String>::new());
    assert_eq!(
        why(of(|s| s.max_bytes_per_frame = None)),
        "minBytesPerFrame and maxBytesPerFrame go together"
    );
    assert_eq!(
        why(of(|s| s.min_bytes_per_frame = Some(Bytes(9001.0)))),
        "minBytesPerFrame must be from 1 B to maxBytesPerFrame"
    );
    assert_eq!(
        why(of(|s| s.min_bytes_per_frame = Some(Bytes(0.0)))),
        "minBytesPerFrame must be from 1 B to maxBytesPerFrame"
    );
    assert_eq!(
        why(of(|s| s.bytes_per_frame = Some(Bytes(3000.0)))),
        "either bytesPerFrame, or minBytesPerFrame and maxBytesPerFrame"
    );
}

// ---- the model ----

/// A station without the part is as it always was: no CPU time, no RAM, no states of them.
#[test]
fn without_a_processor_nothing_is_counted() {
    let (r, obs) = run(&lab("", VIDEO));
    assert!(r.processors.is_empty());
    assert_eq!(pipeline(&r, "detect").max_processing_s, None);
    assert!(obs.paths().iter().all(|p| !p.contains("processor")));
    let json = serde_json::to_string(&r).unwrap();
    assert!(!json.contains("processors") && !json.contains("max_processing_s"));
}

#[test]
fn the_text_says_what_a_processor_has() {
    let net = lab(
        "processor cores 4 memory 2_000_000 receive 6 us send 7 us copy 8 Gbps",
        "stream video cam.eth -> ecu.eth { bytes 2000 to 9000; period 10 ms }
  stream result ecu.eth -> act.eth { bytes 500 }
  pipeline detect on ecu in video emit result proc 2 ms memory 3000 priority 2 rate 4 Gbps
  pipeline fuse on ecu in video proc 1 ms fps 20 phase 3 ms sync",
    );
    let ecu: &Ecu = net.part("ecu").unwrap();
    assert_eq!(ecu.cores, Some(4));
    let p = ecu.station.processor.as_ref().unwrap();
    assert_eq!(p.memory_b, Bytes(2e6));
    assert_eq!((p.receive_work.mean, p.send_work.mean), (us(6.0), us(7.0)));
    assert_eq!(p.copy_rate_bps, Some(gbps(8.0)));
    let detect = Workload {
        name: "detect".into(),
        memory_b: Bytes(3000.0),
        priority: 2,
        input_rate_bps: Some(gbps(4.0)),
    };
    assert_eq!(p.workloads, [detect]);
    assert_eq!(
        net.pipelines[1].trigger,
        PipelineTrigger::Periodic {
            fps: Hertz(20.0),
            phase_s: ms(3.0),
            sync: FrameSync::DomainClock { domain: None },
            inputs: vec![PipelineInput::EthStream {
                stream: "video".into()
            }],
            require_fresh_input: false,
        }
    );
    let s = &net.streams[0];
    assert_eq!(s.bytes_per_frame, None);
    assert_eq!(s.min_bytes_per_frame, Some(Bytes(2000.0)));
    assert_eq!(s.max_bytes_per_frame, Some(Bytes(9000.0)));
}

#[test]
fn the_text_refuses_what_makes_no_sense() {
    let error = |processor: &str, rest: &str| parse(&text(processor, rest)).unwrap_err();
    let of_pipeline = |words: &str| {
        let rest = VIDEO.replace("proc 2 ms", words);
        error("processor", &rest)
    };
    for (got, want) in [
        (
            error("processor speed 3", VIDEO),
            "cores, memory, receive, send, copy",
        ),
        (
            error("", &VIDEO.replace("proc 2 ms", "proc 2 ms memory 5")),
            "need a `processor` in `ecu`",
        ),
        (of_pipeline("phase 1 ms"), "`phase` and `sync` need `fps`"),
        (of_pipeline("sync"), "`phase` and `sync` need `fps`"),
        (
            of_pipeline("speed 3"),
            "sync_domain, memory, priority, rate",
        ),
        (
            error("processor", &VIDEO.replace("in video", "in video, result")),
            "one input starts a pipeline",
        ),
        (
            error("processor", &VIDEO.replace("in video", "")),
            "a pipeline needs `in` an input, or `fps`",
        ),
        (
            error(
                "processor",
                &VIDEO.replace("bytes 1000", "bytes 1000 to 10"),
            ),
            "the smallest frame comes first",
        ),
        (
            error(
                "processor",
                &VIDEO.replace("bytes 1000", "bytes 1000 or 10"),
            ),
            "`or`",
        ),
    ] {
        assert!(got.contains(want), "{got}\n{want}");
        assert!(got.starts_with("line "), "{got}");
    }
    let sensor = text("", "").replace(
        "sensor cam [eth: 1 Gbps]",
        "sensor cam [eth: 1 Gbps] { processor cores 2 }",
    );
    assert!(parse(&sensor)
        .unwrap_err()
        .contains("only an ecu or mcu has `cores`"));
    let switch = text("", "").replace(
        "bridge sw [a b c: 1 Gbps]",
        "bridge sw [a b c: 1 Gbps] { processor }",
    );
    assert!(parse(&switch).unwrap_err().contains("`management`"));
}

#[test]
fn a_processor_that_cannot_be_is_an_error() {
    let error = |f: fn(&mut Processor)| {
        let mut net = lab("processor", VIDEO);
        f(ecu(&mut net));
        simulate(net.to_spec().unwrap()).map(|_| ()).unwrap_err()
    };
    fn detect(p: &mut Processor) -> &mut Workload {
        p.workloads.push(Workload {
            name: "detect".into(),
            ..Workload::default()
        });
        p.workloads.last_mut().unwrap()
    }
    for (got, want) in [
        (
            error(|p| p.memory_b = Bytes(0.0)),
            "`memory` must be at least 1 B",
        ),
        (
            error(|p| p.copy_rate_bps = Some(mbps(0.0))),
            "`copyRate` must be above 0",
        ),
        (
            error(|p| detect(p).name = "other".into()),
            "there is no pipeline `other` on `ecu`",
        ),
        (
            error(|p| {
                detect(p);
                detect(p);
            }),
            "the pipeline has two workloads",
        ),
        (
            error(|p| detect(p).memory_b = Bytes(-1.0)),
            "`memory` cannot be negative",
        ),
        (
            error(|p| detect(p).input_rate_bps = Some(mbps(0.0))),
            "`inputRate` must be above 0",
        ),
    ] {
        assert!(
            got.starts_with("lab.ecu.processor") && got.contains(want),
            "{got}"
        );
    }
    let mut net = lab("processor", VIDEO);
    net.part_mut::<Ecu>("ecu").unwrap().cores = Some(0);
    let got = simulate(net.to_spec().unwrap()).map(|_| ()).unwrap_err();
    assert!(got.contains("`cores` must be at least 1"), "{got}");
}

/// The costs can change during a run; a CPU cannot be put in or taken out.
#[test]
fn the_costs_can_change_during_a_run() {
    let mut sim = LiveSim::new(lab("processor receive 10 us", VIDEO)).unwrap();
    sim.run_until(0.5).unwrap();
    let said = sim
        .edit(|net| {
            ecu(net).receive_work.mean = us(20.0);
            Ok(())
        })
        .unwrap();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].starts_with("lab.ecu.processor: "), "{said:?}");
    let r = sim.finish().unwrap();
    near(work(&r, "receive").1, 50.0 * 10e-6 + 50.0 * 20e-6);
    let mut sim = LiveSim::new(lab("processor", VIDEO)).unwrap();
    let mut refused = |f: fn(&mut Network)| {
        let edit = |net: &mut Network| {
            f(net);
            Ok(())
        };
        assert!(sim.edit(edit).is_err());
    };
    refused(|net| net.part_mut::<Ecu>("ecu").unwrap().station.processor = None);
    refused(|net| net.part_mut::<Ecu>("ecu").unwrap().cores = Some(2));
    refused(|net| ecu(net).memory_b = Bytes(-1.0));
}

#[test]
fn the_control_protocol_edits_a_processor() {
    let mut session = ControlSession::new(LiveSim::new(lab("processor", VIDEO)).unwrap());
    let mut set = |path: &str, value: serde_json::Value| {
        let op = PatchOp {
            op: PatchKind::Set,
            path: format!("nodes.ecu.processor{path}"),
            value: Some(value),
        };
        let request = ControlRequest {
            v: 1,
            id: "1".into(),
            actor: None,
            cmd: ControlCommand::Patch {
                ops: vec![op],
                apply_mode: ApplyMode::LiveOnly,
                dry_run: false,
                expected_revision: None,
            },
        };
        session.handle(request).ok
    };
    assert!(set(".memory_b", 4000.0.into()));
    assert!(set(".receive_work.mean", 1e-3.into()));
    assert!(set(".copy_rate_bps", 1e9.into()));
    let workload = serde_json::json!([{ "name": "detect", "memory_b": 100.0, "priority": 2 }]);
    assert!(set(".workloads", workload));
    assert!(!set(".memory_b", 0.0.into()));
    assert!(!set("", serde_json::Value::Null));
    let ecu: &Ecu = session.live().model().part("ecu").unwrap();
    let p = ecu.station.processor.as_ref().unwrap();
    assert_eq!((p.memory_b, p.receive_work.mean), (Bytes(4000.0), ms(1.0)));
    assert_eq!(p.copy_rate_bps, Some(gbps(1.0)));
    assert_eq!(p.workloads[0].priority, 2);
}
