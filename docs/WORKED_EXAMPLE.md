# Worked example: from a requirement to a failure and its fix

A parking assistant needs the images of its cameras in time. The requirement:

> Every image reaches the ECU within 5 ms. None is lost.

This page takes that sentence to a model, runs it, breaks it, finds out why and repairs it. Every
source, difference and output on this page is made by the tool and compared in CI
(`crates/sysml-cli/tests/worked_example.rs`), so it is what you will see.

## 1. The model

```sh
rsysdsl new parking --network --dir parking
cd parking
```

This writes a crate with one camera, a switch and an ECU. The model is `src/lib.rs`:

<!-- generated: file crates/sysml-cli/tests/worked_example/start.rs -->
```rust
//! The network `parking`. After an edit: `rsysdsl net-watch --once`.

use sysml_net::net::{ms, us, Bytes, Hertz, Seconds};
use sysml_net::net::{Bridge, Ecu, Release, RequirementKind, Sensor, TxPattern};

/// 30 images a second, each sent as one burst, `phase` after the start of its period.
fn images(phase: Seconds) -> Option<Release> {
    Some(Release {
        period_s: Some(Hertz(30.0).period()),
        phase_s: phase,
        pattern: TxPattern::SingleBurst,
        ..Release::default()
    })
}

sysml_net::network! {
    /// A camera, a switch and the ECU that uses the images.
    pub fn network() -> Network = "parking";
    nodes {
        front: Sensor [eth] {}
        sw: Bridge [p1, p2] { set { shared_buffer_b = Some(Bytes(64_000.0)); } }
        ecu: Ecu [eth] {}
    }
    links {
        front_cable: front.eth <-> sw.p1 {}
        ecu_cable: ecu.eth <-> sw.p2 {}
    }
    streams {
        front_video: front.eth -> ecu.eth pcp 4 {
            bytes_per_frame = Some(Bytes(100_000.0));
            release = images(ms(0.0));
            deadline_s = Some(ms(5.0));
        }
    }
    satisfy {
        // Every image arrives within `deadline_s`.
        front_on_time: front_video = RequirementKind::StreamDeadline { max_loss_ratio: 0.0 };
        clocks_agree: gptp = RequirementKind::SyncAccuracy {
            max_offset_s: us(1.0),
            settle_time_s: ms(500.0),
        };
    }
    with |net| {
        net.gptp.grandmaster = Some("ecu".into());
        net.sim.duration_s = Seconds(1.0);
        net.sim.warmup_s = ms(200.0);
    }
}

// Checks this network in `cargo test` and lets `src/bin/emit.rs` write it. Every network needs it.
sysml_net::sysml_checks!(network);
```

The requirement is in `satisfy`: `front_video` has to meet its `deadline_s`, with nothing lost. The
second requirement says how far the clocks may be apart; it matters in step 6.

## 2. The compiler checks the structure

A cable to a port that does not exist, a stream from a port without a cable or a priority of 9 does
not compile. From another network, in which a cable goes to `sw.p4` of a switch with three ports:

<!-- generated: file crates/sysml-net/tests/ui/network_missing_port.stderr -->
```text
error[E0425]: cannot find type `p4` in module `sw`
  --> tests/ui/network_missing_port.rs:16:29
   |
 3 | / sysml_net::network! {
 4 | |     pub fn model() -> Network = "zone";
 5 | |     nodes {
 6 | |         sw: Bridge [p1, p2, p3] {
...  |
16 | |         ecu: ecu.eth <-> sw.p4 {}
   | |                             ^^
...  |
24 | | }
   | |_- similarly named struct `p1` defined here
   |
help: a struct with a similar name exists
   |
16 -         ecu: ecu.eth <-> sw.p4 {}
16 +         ecu: ecu.eth <-> sw.p1 {}
   |
```

## 3. Run it

```sh
rsysdsl net-watch --once
```

This compiles the crate, checks addresses, loops and buffers, and simulates one second:

<!-- generated: watch start -->
```text
== round 1 at 0.0 s ==
parking: 0 warning(s), 0 draft(s), 0 finding(s) (0 error(s))
run 1 s: all requirements pass; worst clock offset 269.5 ns
first report
```

Without `--once` it stays and does this again after every save.

The last line of the model, `sysml_checks!`, makes `cargo test` check the network too: that its SysML
is valid, and that no address, loop or buffer is wrong. It finds the mistake of the next step.

## 4. The change that breaks it

A second camera, with the same images, on a new port of the switch:

<!-- generated: diff start two_cameras -->
```diff
 sysml_net::network! {
-    /// A camera, a switch and the ECU that uses the images.
+    /// Two cameras, a switch and the ECU that uses the images.
     pub fn network() -> Network = "parking";
         front: Sensor [eth] {}
-        sw: Bridge [p1, p2] { set { shared_buffer_b = Some(Bytes(64_000.0)); } }
+        rear: Sensor [eth] {}
+        sw: Bridge [p1, p2, p3] { set { shared_buffer_b = Some(Bytes(64_000.0)); } }
         ecu: Ecu [eth] {}
         ecu_cable: ecu.eth <-> sw.p2 {}
+        rear_cable: rear.eth <-> sw.p3 {}
     }
         }
+        rear_video: rear.eth -> ecu.eth pcp 4 {
+            bytes_per_frame = Some(Bytes(100_000.0));
+            release = images(ms(0.0));
+            deadline_s = Some(ms(5.0));
+        }
     }
         front_on_time: front_video = RequirementKind::StreamDeadline { max_loss_ratio: 0.0 };
+        rear_on_time: rear_video = RequirementKind::StreamDeadline { max_loss_ratio: 0.0 };
         clocks_agree: gptp = RequirementKind::SyncAccuracy {
```

It compiles: every name is right. But:

<!-- generated: watch two_cameras -->
```text
== round 1 at 0.0 s ==
parking: 0 warning(s), 0 draft(s), 2 finding(s) (1 error(s))
run 1 s: not passed: front_on_time, rear_on_time; worst clock offset 269.5 ns
info [coherent_burst_backlog] parking.sw.p2 queue 4: front_video, rear_video (2 inputs) converge; backlog <= 105.6 kB, delay <= 0.856 ms (worst alignment 105.6 kB, 0.856 ms)
error [buffer_overflow_risk] parking.sw: shared buffer 64.0 kB; one port's backlog bound is 105.6 kB
changed since the last save:
  + links[rear_cable]
  + nodes[sw].ports[p3]
  + nodes[rear]
  + requirements[rear_on_time]
  + streams[rear_video]
  + finding: info [coherent_burst_backlog] parking.sw.p2 queue 4: front_video, rear_video (2 inputs) converge; backlog <= 105.6 kB, delay <= 0.856 ms (worst alignment 105.6 kB, 0.856 ms)
  + finding: error [buffer_overflow_risk] parking.sw: shared buffer 64.0 kB; one port's backlog bound is 105.6 kB
  ~ run: pass -> fail
  ~ requirement front_on_time: pass -> fail (24 lost and 0 late of 24 frames (100 %) on front_video)
  + requirement rear_on_time: fail (24 lost and 0 late of 24 frames (100 %) on rear_video)
  ~ requirement clocks_agree: max |offset from GM| after 0.5 s = 269.5 ns (sw, 1010 samples) -> max |offset from GM| after 0.5 s = 269.5 ns (sw, 1515 samples)
  ~ stream front_video: delivered 24 -> 0, lost 0 -> 24
  ~ stream front_video: max latency 852.27 us -> -
  + stream rear_video
```

## 5. Find out why

The report already names the switch and its buffer. To see it happen, write the network as SysML and
record a run:

```sh
cargo run -q --bin emit > parking.sysml
rsysdsl net-sim parking.sysml --out run
```

<!-- generated: sim two_cameras -->
```text
error[buffer_overflow_risk]: parking.sw: shared buffer 64.0 kB; one port's backlog bound is 105.6 kB
wrote run (225 states, 33805 changes); query with: rsysdsl net-query run '<path or glob>' --at <seconds>, view with: rsysdsl net-view run -o run.html
fail: front_on_time: 24 lost and 0 late of 24 frames (100 %) on front_video; limit 0 %
more: rsysdsl net-query run 'parking.front_video.framesLost' --at 0.201239086
fail: rear_on_time: 24 lost and 0 late of 24 frames (100 %) on rear_video; limit 0 %
more: rsysdsl net-query run 'parking.rear_video.framesLost' --at 0.201556441
```

Each failure gives the command that shows the moment it happened. The same command reads any other
state. This is the switch's buffer at the moment of the first loss:

```sh
rsysdsl net-query run parking.sw.sharedBufferUsed --at 0.201239086
```

<!-- generated: query parking.sw.sharedBufferUsed 0.201239086 -->
```json
[
  {
    "path": "parking.sw.sharedBufferUsed",
    "t_ns": 201239086,
    "value": 63924.0,
    "rendered": "63924 [B]",
    "since_ns": 201236473
  }
]
```

The buffer holds 64 kB, and it is full. Both cameras send an image of 100 kB at the same moment. The
two bursts arrive at 2 Gbit/s together, the cable to the ECU takes 1 Gbit/s, and the rest has to
wait in the switch.

To look at it as a page: `rsysdsl net-view run -o run.html`.

## 6. Repair it

A larger buffer would do, and costs money. Sending the images at different times is free:

<!-- generated: diff two_cameras fixed -->
```diff
             bytes_per_frame = Some(Bytes(100_000.0));
-            release = images(ms(0.0));
+            release = images(ms(16.0)); // half a period after the front camera
             deadline_s = Some(ms(5.0));
```

<!-- generated: watch fixed -->
```text
== round 1 at 0.0 s ==
parking: 0 warning(s), 0 draft(s), 2 finding(s) (0 error(s))
run 1 s: all requirements pass; worst clock offset 269.5 ns
info [coherent_burst_backlog] parking.sw.p2 queue 4: front_video, rear_video (2 inputs) converge; backlog <= 2.2 kB, delay <= 0.017 ms (worst alignment 105.6 kB, 0.856 ms)
warning [buffer_overflow_risk] parking.sw: shared buffer 64.0 kB; with the bursts aligned the worst way (start-up, lost sync) the ports' bounds add up to 105.6 kB
changed since the last save:
  ~ streams[rear_video].traffic.phase_s: 0.0 -> 0.016
  + finding: info [coherent_burst_backlog] parking.sw.p2 queue 4: front_video, rear_video (2 inputs) converge; backlog <= 2.2 kB, delay <= 0.017 ms (worst alignment 105.6 kB, 0.856 ms)
  + finding: warning [buffer_overflow_risk] parking.sw: shared buffer 64.0 kB; with the bursts aligned the worst way (start-up, lost sync) the ports' bounds add up to 105.6 kB
  - finding: info [coherent_burst_backlog] parking.sw.p2 queue 4: front_video, rear_video (2 inputs) converge; backlog <= 105.6 kB, delay <= 0.856 ms (worst alignment 105.6 kB, 0.856 ms)
  - finding: error [buffer_overflow_risk] parking.sw: shared buffer 64.0 kB; one port's backlog bound is 105.6 kB
  ~ run: fail -> pass
  ~ requirement front_on_time: fail -> pass (0 lost and 0 late of 24 frames (0 %) on front_video)
  ~ requirement rear_on_time: fail -> pass (0 lost and 0 late of 24 frames (0 %) on rear_video)
  ~ stream front_video: delivered 0 -> 24, lost 24 -> 0
  ~ stream front_video: max latency - -> 852.27 us
  ~ stream rear_video: delivered 0 -> 24, lost 24 -> 0
  ~ stream rear_video: max latency - -> 852.27 us
```

All requirements pass. The error has become a warning, and it is worth reading: this repair depends
on the clocks. While they are not yet synchronized, right after the start, the bursts can still meet.
That is why the model has the requirement `clocks_agree`; without it the check does not trust the
different start times and keeps the error.

## 7. The same in SysML

`parking.sysml`, which `emit` writes, holds the same network for every other SysML v2 tool. The
second stream:

<!-- generated: sysml fixed -->
```text
        #stream flow rear_video of UdpDatagram from rear.eth to ecu.eth {
            attribute :>> deadline = 0.005 [s];
            attribute :>> release {
                attribute :>> period = 0.03333333333333333 [s];
                attribute :>> phase = 0.016 [s];
                attribute :>> pattern = TxPattern::singleBurst;
            }
            attribute :>> packetization {
                attribute :>> pcp = 4;
            }
            attribute :>> bytesPerFrame = 100000.0 [B];
        }
```

`rsysdsl net-import parking.sysml` turns it back into Rust.
