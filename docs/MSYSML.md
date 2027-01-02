# Modelling a system in one `.msysml` file

For people and coding agents that write models. You need the program `rsysdsl` and no Rust:

| Command | What it does |
| --- | --- |
| `rsysdsl new m.msysml` | writes the model below to a file, for you to change |
| `rsysdsl check m.msysml` | reads and checks the model, in well under a second: do it after every step |
| `rsysdsl explain missing_unit` | says what a code of a finding means and how it is usually repaired ([all codes](CODES.md)) |
| `rsysdsl check -` | checks a text on standard input, so that it can be tried before it is written; `check m.msysml --patch -` tries a change on a file |
| `rsysdsl review --requirements m.msysml` | reviews requirements that have no design yet: contradictions, copies, what cannot be tested or traced |
| `rsysdsl run m.msysml --steps 600 --dt 0.1` | compiles the model to WebAssembly and runs it here: values, modes and requirements |
| `rsysdsl run m.msysml --steps 0 --emit-wasm m.wasm` | writes the compiled WebAssembly binary |
| `rsysdsl net-sim m.msysml` | simulates the network of the model (see "A network"): lost and late frames, clocks, requirements |
| `rsysdsl net-wasm --wasm msysml_playground.wasm --model m.msysml --feed - --feed-map cam=cam.eth --pcapng out.pcapng` | runs the network in WebAssembly (`wasmi`) with streaming PCAPNG input/output |
| `rsysdsl view m.msysml -o m.html` | diagrams; `paint` instead of `view`: parts that move, with the model running in the page |

`check` prints JSON. Each of the `diagnostics` has the `line`, the `problem` and a `fix`. The model is finished when it
says `"ok": true` with no `diagnostics`, and `run` shows that it behaves as the source says.

## Rules

- **Source:** a `///` comment above each part, value and requirement says where it comes from:
  `/// Source: Cooler sheet, line 3: "12 V"`.
- **Never invent a value.** What the source does not say is `attr mass = TBD("not in the sheet") [kg]`; a part, port,
  connection or requirement that is open gets `@tbd("reason")` after its name. That is also the place for what is
  undecided and has no number: `part Box @tbd("how loud it may be is not decided") { ... }`. A comment is not enough.
- **At the end, go through the source line by line** and name for each line where it stands in the model: a value that
  nothing computes with (a supply voltage) is easily forgotten, and no check can find it.
- **Every value has a unit** of SI: `[kg]`, `[W]`, `[V]`, `[Pa]`, `[K]`, `[s]`, `[m^3]`, `[J/K]`, `[1/s]`, or `[1]` for a
  plain number. Factors are converted (`0.5 [kg] <= 600.0 [g]`), but `°C` has another zero than `K`: use `K`.
- **Every requirement** has an ID and a `require` that can be computed, and a part that `satisfy`s it with a `bind` to a
  value of the design.
- Write numbers with a decimal point: `1.0 / 2.0`.
- A value of what a part specializes gets its number with `:>>`: `part BigFan :> Fan { attr :>> rated = 90.0 [W] }`.
- A warning points at a line that is missing or makes no difference: ports that fit and are not connected, a value that
  no `require` uses, a state that no part exhibits. Finish the line, or remove what nothing needs.
- A name is given once in its package.

## A model

```msysml
pkg Cooler {
  /// Source: sheet, line 1: "the switch starts the fan"
  item Start { attr level = 1.0 [1] }
  item Stop {}
  port CommandPort { out start : Start; out stop : Stop }
  interface CommandLink { end source : CommandPort; end sink : ~CommandPort }

  /// Source: sheet, line 2: "a switch"
  part Switch { port cmd : CommandPort }

  /// Source: sheet, line 3: "45 W, runs for 5 s"
  part Fan {
    port cmd : ~CommandPort
    attr rated = 45.0 [W] @role(power)
    attr power = 0.0 [W]
    attr runTime = 5.0 [s]
    attr mass = TBD("not in the sheet") [kg]
    exhibit FanMode
  }

  /// Source: sheet, line 4: "a plate of 200 J/K at 350 K, in air of 300 K"
  part Cooler {
    part switch : Switch
    part fan : Fan
    connect switch.cmd -> fan.cmd via CommandLink
    satisfy PowerLimit id: "PWR-001" (bind total = budget(power))
    satisfy PlateLimit id: "TMP-001" by plate (bind actual = plate.temp)
    part plate : Plate
  }
  part Plate {
    attr temp = 350.0 [K]
    attr air = 300.0 [K]
    attr loss = 20.0 [W/K]
    attr capacity = 200.0 [J/K]
  }

  action StartFan(f: &mut Fan) { f.power = f.rated }
  action StopFan(f: &mut Fan) { f.power = 0.0 }

  state FanMode on Fan {
    initial Off
    mode Off entry: StopFan
    mode On entry: StartFan
    on Start from Off -> On when event.level > 0.5
    on Stop from On -> Off
    after runTime from On -> Off
  }

  /// The plate gives its heat to the air.
  calc cooling(temp: K, air: K, loss: W/K, capacity: J/K) -> K/s (rate_of: Plate::temp) {
    let heat = loss * (temp - air);
    -(heat / capacity)
  }

  /// Source: sheet, line 5: "at most 50 W"
  req PowerLimit "PWR-001" @rationale("Source: sheet, line 5") {
    attr total = 0.0 [W]
    attr limit = 50.0 [W]
    require total <= limit
  }
  /// Source: sheet, line 6: "the plate stays under 360 K"
  req PlateLimit "TMP-001" @rationale("Source: sheet, line 6") {
    attr actual = 0.0 [K]
    attr limit = 360.0 [K]
    require actual < limit
  }
}
```

`rsysdsl run cooler.msysml --steps 100 --dt 0.1 --event 1:Start` starts the fan after 1 s, and gives `On` at 1 s and
`Off` at 6 s in `history`, and the plate at about 318 K in `attrs`.

## The parts of the language

| You want | Write |
| --- | --- |
| a part that is a kind of another, with another value | `part BigFan :> Fan { attr :>> rated = 90.0 [W] }` |
| a port for a newer device that still takes the old one | `port Usb3Port :> UsbPort {}`: it connects to a `~UsbPort` as well as to a `~Usb3Port`. Two different special kinds of one port do not connect |
| a definition that is only a base for others | `abstract part Motor {}`, also before `port`, `item`, `interface` and the other kinds of things; not before `req`, `calc`, `action` or `state`, where it has no effect and is refused |
| a value that is computed | `attr heat = voltage * current [W]` |
| a value that counts in a sum | `@role(power)` after it (also `mass`, `latency`); `budget(power)` is the sum over the part and all in it, and stands in the `bind` of a `satisfy` |
| a requirement met by a value of a part inside | inside the part: `satisfy R id: "R-1" by fan (bind actual = fan.speed)` |
| a requirement on a value of the part itself | `req Light "R-2" on Fan { require mass <= 2.0 [kg] }`: the `mass` of every `Fan` that satisfies it, with no `bind`; also `fan.mass` |
| something true or false | `attr isHeavy : Boolean = mass > 2.0 [kg]`: the unit is that of the number. A comparison needs no `: Boolean`, and what redefines an attribute (`attr :>> isHeavy = true`, `attr :>> mode = Mode::On`) has the type of the first |
| a number for something true or false | `if isHot then 1.0 else 0.0`. Nothing else computes with it: `isHot + 1.0` and `isHot == 1.0` are refused. Nor is a number true or false: `if 2.0 then …` is refused, `if load > 2.0 then …` is not |
| a value out of a list | `enum Mode { Off, On }`, `attr mode : Mode = Mode::On`, and in a requirement `require mode == Mode::Off`. A `run` does not compute with it |
| a requirement that holds only sometimes | `req Slow "R-3" on Drone { assume isRaining; require speed <= 1.0 [m/s] }` |
| a value that is seen from outside, or hidden inside | `out attr speed = 1.0 [m/s]`, `private attr speed = 1.0 [m/s]`; a port that has it shows it too |
| a requirement that a value can be measured | `req Access "R-4" on Fan { exposes speed; }`: a `Fan` with neither `out attr speed` nor a port for it is reported |
| a formula | `calc heat(p: W, t: s) -> J { p * t }`, with `let x = ...;` before the result |
| functions | `sqrt abs min max floor round sin cos tan pow`, and `if a > b then a else b` |
| an action | `action Heat(h: &mut Heater) { h.power = 5.0; h.count = h.count + 1.0 }`: assignments, and steps |
| a thing that is done, without saying how | `step warmUp` in an action. Steps and assignments happen in the order in which they are written; each step has its own name. A `run` computes the assignments and lists the steps in `not_simulated` |
| a package that uses another | `pkg B { import A::* }` |

**States.** `state S on Part { ... }` with `initial`, `mode M entry: A exit: B do: C` (each optional, each an action), and
transitions, all with `effect: Action` if needed:

- `on Event from A -> B when temp > 280.0 and event.level > 0.5`: a guard names the values of the part, and those of
  the event as `event.x`;
- `after 2.0 [s] from A -> B`: a time or a value of the part, counted again each time that `A` begins;
- `when temp > hottest from A -> B effect: Count`: a condition, tried in every step.

Write limits and times as values of the part and use their names, not numbers: only so can a run try others. Units are
converted: grams of an event may be compared with kilograms of the part.

In a transition the `exit` action comes first, then the `effect`, then the `entry` action. A state acts on the values of
its own part only: what another part has to know goes there as an event, or both values stand in one part.

**Laws.** `calc f(...) -> K/s (rate_of: Part::temp)` is how `temp` changes. The parameters are values of the same part,
by name, and the result is per second. A value has one law: add up all that changes it.

## A network

An Ethernet network stands beside the packages, one in a file, or alone in a `.net` file. `check` reads it too, `emit`
writes it as SysML, and `net-sim` runs it; add `--strict` for exit code 1 when a requirement fails. What is not in these
tables is an error with its line.

```
net Lab {
  duration 2 s
  gptp grandmaster host
  sensor cam [eth: 1 Gbps vlan 100] { drift_ppm 8 }
  ecu host [eth: 1 Gbps vlan 100]
  switch sw [a b: 1 Gbps vlan 100] { kind time_aware; management 2000 }
  link cable1 cam.eth <-> sw.a delay 20 ns
  link cable2 sw.b <-> host.eth
  stream video cam.eth -> host.eth vlan 100 pcp 5 { bytes 40000; period 33 ms; deadline 10 ms }
  req R_SYNC: sync_accuracy max_offset 1 us settle 1 s
  req R_VIDEO: stream_deadline video max_loss 0.0
}
```

A statement ends with its line or with `;`. A time has a unit (`s ms us ns`), a rate too (`Gbps Mbps Kbps`), a size is in
bytes. `[ ]` around a unit, `:` after a name and `,` between ports are allowed.

| Statement | Meaning |
| --- | --- |
| `duration`, `warmup` | how long it runs (1 s if not given), and how long nothing is counted |
| `seed 42`, `trace off\|summary\|events\|full` | the same seed gives the same run; how much `--out` records |
| `gptp grandmaster N sync_interval 125 ms kp 0.7 ki 0.3` | the clock that all follow; the interval is 1 s, 500 ms, 250 ms, 125 ms, ...; `kp` and `ki` are for the control loop of every clock |
| `gptp domain 3` | the number of that time in its messages, from 0 to 127; 0 if not given |
| `sync_link cable1 master N` | `N` gives the time to the other end of `cable1`. With one of them, all that follow the clock need theirs; without any, the way of the time is found |
| `sync_domain backup domain 1 gm N log_sync -3` | one more time, with its own grandmaster; the interval is 2 to the power of `log_sync` seconds |
| `sensor ecu mcu actuator station switch` | a node with its ports: `[p1 p2: 1 Gbps vlan 100 vlan 200]`. The first `vlan` is that of frames without a tag |
| `link name a.p <-> b.q delay 20 ns` | a cable |
| `stream name a.p -> b.q vlan 100 pcp 5 { ... }` | data that is sent again and again; `pcp` from 0 to 7, 7 goes first |
| `mipi name from cam to ecu.csi0 fps 30 bytes 2073600 transfer 12 ms fifo 4` | a camera that is wired to the ECU: one frame takes `transfer`, and `fifo` frames have room |
| `pipeline name on ecu in video emit a, b proc 3 ms inflight 4` | work on each frame of a stream or `mipi`, which then sends the streams `a` and `b` |
| `pipeline name on ecu in video, lidar emit a proc 3 ms fps 20 phase 2 ms sync` | the same 20 times per second, on the newest frame of each input. With `sync` the ECU's gPTP clock sets the time, with `sync_domain name` the clock of that domain; otherwise its own |
| `pipeline ... memory 2000000 priority 1 rate 4 Gbps` | what a run asks of the ECU's `processor`: RAM, its place before others, and CPU time for its input at this rate. All may be left out |
| `service name id 101 provider N subs a, b offer_at 10 ms` | a SOME/IP service; its events are the streams from `N` to `a` and `b` |
| `req ID: sync_accuracy max_offset 1 us settle 1 s domain backup` | no clock is further off after `settle`; without `domain`, for the clock of `gptp` |
| `req ID: stream_deadline video max_loss 0.01` | at most this share of the frames is lost or late |

| In the `{ }` of a node | Meaning |
| --- | --- |
| `drift_ppm 8`, `start_offset 4 us` | what its clock really does; if not given, the seed decides |
| `port eth vlan 100 rate 100 Mbps mac "02:00:00:00:00:01" ip "10.0.0.1"` | more about one port |
| `port a frame_limits '{"rx_untagged": 1518, "rx_tagged": 1522, "tx": 1522}'` | the longest frames that it takes and sends, in bytes |
| `queue_capacity 65536` | bytes that each queue holds |
| `shaper 400 Mbps` | not a switch: the most that it sends |
| `allow "ip_clash: why"` | a finding of the network check that is meant so |
| `kind time_aware\|transparent` | switch: has its own clock in step, or only corrects the messages |
| `forwarding store_and_forward\|cut_through`, `loop_protection none\|stp\|rstp\|mstp\|erps`, `shared_buffer 262144` | switch |
| `processor cores 2 memory 67108864 receive 5 us send 5 us copy 8 Gbps` | not for a switch: receiving, pipelines and sending share its CPU cores and its RAM (bytes). `receive` and `send` are the CPU time per Ethernet frame, `copy` how fast the CPU copies them. All words may be left out; only an `ecu` or `mcu` has `cores` |
| `management 2000` | switch: its small processor, which handles the clock messages, takes 2000 of them per second, and is slower to sync when it has more to do. Without a number: the times of the library |
| `rule name [a] vlan 100 pcp 5 -> drop` | switch: what happens to such frames from port `a`: `drop`, `redirect b`, `requeue 3` or `count`. What is left out matches all; the first rule that matches decides. `gptp` in place of or after the VLAN means the clock messages |
| `rule name [a] vlan 100 -> set vlan 200 set dscp 46 requeue 6` | switch: the rule changes the frame, then acts. Fields: `vlan`, `pcp`, `untagged`, `dscp`, `dst_mac`, `src_mac`, `dst_ip`, `src_ip`, `dst_port`, `src_port`; addresses in double quotes |
| `rule name [a] egress [b] gptp -> requeue 7` | switch: for frames that leave, here by port `b`; the first ports, where they came in, may be left out. Also for the switch's own clock messages. No `redirect` |
| `management_port cpu0` | switch: the name of the port of its small processor |
| `multicast_control memory 65536 query_interval 125 s max_response 10 s software` | switch: its small processor directs multicast. Listeners join a `group` by a message; the processor keeps the list in `memory` bytes of its RAM and writes the switch's table. With `software` it also forwards itself what the table has no room for. All words may be left out |
| `multicast_entries 16`, `unknown_multicast flood\|drop` | switch: how many groups its table holds, and what happens to a group that is not in it |
| `l2_tables '{ ... }'`, `tcam_entry '{ ... }'` | switch: its VLANs and addresses, and one more `rule`, in full. JSON on one line in single quotes, with the fields of `L2Forwarding` and `TcamRule` in `sysml-net`; a field that they do not have is an error |

| In the `{ }` of a stream | Meaning |
| --- | --- |
| `bytes 2000 to 9000` | every frame has another size, drawn from this range |
| `bytes 40000`, `period 33 ms`, `phase 2 ms` | size and time of each frame (1400 bytes and 10 ms if not given), and when the first is sent |
| `deadline 10 ms` | a later frame counts as late |
| `pattern paced\|single_burst\|per_line_burst`, `active_fraction 0.8`, `lines 32` | how a frame is spread over its period; `paced`, evenly, if not given |
| `udp_payload 1400`, `ip v4\|v6` | how it is cut into packets; these are IPv4 with 1400 bytes each if not given |
| `group "video"`, `broadcast` | sent once to all with the same group, or to all |
| `join_at 2 s`, `leave_at 5 s` | the receiver listens to the `group` only from then, or until then. Some switch needs `multicast_control` |
| `group_mac "01:00:5e:00:00:07"`, `udp_multicast "239.0.0.7" 5000` | the address of a `group`; if not given, it is chosen |

## Requirements before there is a design

A requirement may name an item that nobody has modelled: `req BatteryMass "SYS-001" on Battery { require mass <= 5.0 [kg] }`.
The [requirements desk](../examples/requirements_desk/README.md) is a page that reviews such a text while it is written:
contradictions, copies, and what cannot be tested or traced. It adds the items that are named as abstract parts marked
`@tbd`, and saves the model for the design to go on from.
`rsysdsl review --requirements m.msysml` says the same in the terminal: do it after each change of the requirements.
Once the item is modelled, the review compares its values with the limits too.

A requirement can also say where it comes from, who wants it and how it is tested. All of it goes into the SysML:

```msysml
concern Safety { stakeholder operator : Operator; }
req RobotMass "SYS-001" on Robot {
  attr priority = 1;                 // 1 is first; risk, effort and stability work the same way
  stakeholder customer : Customer;   // who wants it
  concern Safety;                    // what it is about, for more than one requirement
  actor floor : Floor;               // who or what else takes part: its values can be used
  assume floor.slope <= 0.09 [rad];
  require mass <= 60.0 [kg]
}
req BatteryMass "SYS-007" on Battery refines RobotMass { require mass <= 28.0 [kg] }

verify WeighIt on Robot { verifies RobotMass; pass if mass <= 60.0 [kg] }
part Prototype :> Robot { not satisfy RobotMass; }   // known, and said: `check` still reports it
```

## Try it

```sh
rsysdsl run m.msysml --steps 600 --dt 0.1 --event 5:Start --event 20:Stop --set Plate::temp=280
```

- The run lasts `steps` times `dt` seconds. An event has to come before its end.
- `history` has the time of each change of mode, `states` the last mode, `attrs` the last values.
- `requirements` tells which hold. One that held and was then missed, even for a moment, is false, with the time in
  `missed_first_at_s`; one that begins as missed has to hold at the end. `ok` is false when one is false, and so is the exit
  code (1): that is a result, not a crash.
- `not_linked` lists the requirements that no value of the design reaches: they are false until a `satisfy` has a
  `bind`. A value that was measured, and that no part has, is marked in the requirement: `attr t = 9.0 [ms] @evidence`.
- `--event <seconds>:<Item>` sends an event to all states. Its values are those of the `item`.
- `--set <Part::value>=<number>` begins with another value, in the unit that the model gives it: try the edges (too
  hot, empty, no power). It works for the values of an event too: `--set Start::amount=200`.
- Values are named by the type: `Fan::power`, also for the only one of a kind (`Cooler::fan::power` is the same). Where a part has two or more of one type, each has values of its own:
  `Cooler::left::power`, and its own mode of each state (`Cooler_left_FanMode` in `states`).
- A value that is `TBD` is listed in `began_with_0_as_the_model_gives_no_value`: a result that needs it means nothing
  until you try it with `--set`. `not_simulated` says what cannot be computed, and why.
- Take `dt` well below the shortest time and the fastest change in the model.

A comment that is not for the model starts with `//`.
