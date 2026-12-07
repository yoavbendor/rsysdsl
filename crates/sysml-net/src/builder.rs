//! `net-config`: write NetSensorsRef-shaped SysML v2 for any point of the target space.
//!
//! The output is ordinary, editable model text with explicit parts, links, `#stream` flows and
//! `allocate` statements (routing by shortest path). Nothing about it is special to the
//! simulator: the simulator reads it back through lift and [`crate::elaborate`].

use std::collections::VecDeque;
use std::fmt::Write as _;

use crate::sim::Rng;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Topology {
    /// sw1 is the core; every other switch hangs off it.
    Star,
    /// sw1 - sw2 - ... - swN.
    Line,
    /// A line closed back to sw1 (N >= 3).
    Ring,
    /// Binary tree rooted at sw1.
    Tree,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpMode {
    V4,
    V6,
    /// Class B (8 KiB datagrams) over IPv6, the others over IPv4 (as NetSensorsRef).
    Mixed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phases {
    /// Every phase 0: the coherent-burst worst case.
    Coherent,
    /// Sensor i of n starts at i/n of its own period.
    Staggered,
    /// Uniform in [0, period) from the seed.
    Random,
}

#[derive(Debug, Clone)]
pub struct BuilderParams {
    pub package: String,
    pub system: String,
    pub sensors: u32,
    /// Weights of the classes A (2 Mbit/s @10 fps), B (8 @20), C (32 @30, control), D (128 @30).
    pub mix: [u32; 4],
    pub switches: u32,
    pub topology: Topology,
    pub ecus: u32,
    pub ip: IpMode,
    pub phases: Phases,
    /// `paced`, `perLineBurst` or `singleBurst`; None keeps the library default.
    pub pattern: Option<String>,
    /// `timeAware` or `transparent`.
    pub bridge_kind: String,
    pub duration_s: f64,
    pub warmup_s: f64,
    pub seed: u64,
    /// `off`, `summary`, `events` or `full`.
    pub trace_level: String,
    pub trace_sample_interval_s: f64,
}

impl Default for BuilderParams {
    fn default() -> Self {
        Self {
            package: "NetSensorsGen".into(),
            system: "net".into(),
            sensors: 8,
            mix: [1, 1, 1, 1],
            switches: 2,
            topology: Topology::Line,
            ecus: 2,
            ip: IpMode::Mixed,
            phases: Phases::Coherent,
            pattern: None,
            bridge_kind: "timeAware".into(),
            duration_s: 10.0,
            warmup_s: 2.0,
            seed: 1,
            trace_level: "events".into(),
            trace_sample_interval_s: 1.0e-3,
        }
    }
}

struct Class {
    letter: char,
    def: &'static str,
    doc: &'static str,
    fps: f64,
    rate: &'static str,
    period: f64,
    period_txt: &'static str,
    lines: u32,
    payload: &'static str,
    speed: &'static str,
    pcp: Option<u8>,
    v6_default: bool,
}

const CLASSES: [Class; 4] = [
    Class {
        letter: 'a',
        def: "SensorA2M10",
        doc: "2 Mbit/s at 10 fps, unfragmented 1472 B datagrams over 100BASE-T1.",
        fps: 10.0,
        rate: "2.0E6",
        period: 0.1,
        period_txt: "0.1",
        lines: 16,
        payload: "1472.0",
        speed: "100.0E6",
        pcp: None,
        v6_default: false,
    },
    Class {
        letter: 'b',
        def: "SensorB8M20",
        doc: "8 Mbit/s at 20 fps, 8 KiB datagrams (fragmented).",
        fps: 20.0,
        rate: "8.0E6",
        period: 0.05,
        period_txt: "0.05",
        lines: 32,
        payload: "8192.0",
        speed: "100.0E6",
        pcp: None,
        v6_default: true,
    },
    Class {
        letter: 'c',
        def: "SensorC32M30",
        doc: "32 Mbit/s at 30 fps; control input. 1472 B datagrams.",
        fps: 30.0,
        rate: "32.0E6",
        period: 0.033333,
        period_txt: "0.033333",
        lines: 64,
        payload: "1472.0",
        speed: "1.0E9",
        pcp: Some(5),
        v6_default: false,
    },
    Class {
        letter: 'd',
        def: "SensorD128M30",
        doc: "128 Mbit/s at 30 fps, 63 KiB datagrams (44 IPv4 fragments each).",
        fps: 30.0,
        rate: "128.0E6",
        period: 0.033333,
        period_txt: "0.033333",
        lines: 128,
        payload: "64000.0",
        speed: "1.0E9",
        pcp: None,
        v6_default: false,
    },
];

/// SysML real literal (`2.5E-8`, `0.0125`).
fn real(x: f64) -> String {
    if x == 0.0 {
        return "0.0".into();
    }
    if (1e-3..1e6).contains(&x.abs()) {
        let s = format!("{x}");
        if s.contains('.') {
            s
        } else {
            format!("{s}.0")
        }
    } else {
        let s = format!("{x:E}");
        match s.split_once('E') {
            Some((m, e)) if !m.contains('.') => format!("{m}.0E{e}"),
            _ => s,
        }
    }
}

struct Graph {
    names: Vec<String>,
    /// (node a, port a, node b, port b, link name, propagation delay)
    links: Vec<(usize, String, usize, String, String, f64)>,
}

impl Graph {
    fn path(&self, src: usize, dst: usize) -> Option<Vec<usize>> {
        let n = self.names.len();
        let is_switch = |i: usize| self.names[i].starts_with("sw");
        let mut prev = vec![None; n];
        let mut seen = vec![false; n];
        seen[src] = true;
        let mut q = VecDeque::from([src]);
        while let Some(u) = q.pop_front() {
            if u == dst {
                break;
            }
            if u != src && !is_switch(u) {
                continue;
            }
            for (li, l) in self.links.iter().enumerate() {
                let v = if l.0 == u {
                    l.2
                } else if l.2 == u {
                    l.0
                } else {
                    continue;
                };
                if !seen[v] {
                    seen[v] = true;
                    prev[v] = Some((u, li));
                    q.push_back(v);
                }
            }
        }
        if !seen[dst] {
            return None;
        }
        let mut out = Vec::new();
        let mut cur = dst;
        while cur != src {
            let (u, li) = prev[cur]?;
            out.push(li);
            cur = u;
        }
        out.reverse();
        Some(out)
    }
}

/// Write the configuration as SysML v2 text (one package that imports `SysmlStdNet`).
pub fn build(p: &BuilderParams) -> Result<String, String> {
    if p.sensors == 0 || p.switches == 0 || p.ecus == 0 {
        return Err("sensors, switches and ecus must be >= 1".into());
    }
    if p.mix.iter().sum::<u32>() == 0 {
        return Err("--mix needs at least one non-zero weight".into());
    }
    if !matches!(p.bridge_kind.as_str(), "timeAware" | "transparent") {
        return Err(format!(
            "bridge kind `{}`: timeAware or transparent",
            p.bridge_kind
        ));
    }
    if let Some(pat) = &p.pattern {
        if !matches!(pat.as_str(), "paced" | "perLineBurst" | "singleBurst") {
            return Err(format!(
                "pattern `{pat}`: paced, perLineBurst or singleBurst"
            ));
        }
    }
    if !matches!(
        p.trace_level.as_str(),
        "off" | "summary" | "events" | "full"
    ) {
        return Err(format!("trace level `{}`", p.trace_level));
    }

    // ---- sensor counts per class (largest remainder) ----
    let wsum: u32 = p.mix.iter().sum();
    let mut counts: Vec<u32> = p.mix.iter().map(|w| p.sensors * w / wsum).collect();
    let mut rem: Vec<(u32, usize)> = p
        .mix
        .iter()
        .enumerate()
        .map(|(i, w)| ((p.sensors * w) % wsum, i))
        .collect();
    rem.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut left = p.sensors - counts.iter().sum::<u32>();
    for (_, i) in rem {
        if left == 0 {
            break;
        }
        if p.mix[i] > 0 {
            counts[i] += 1;
            left -= 1;
        }
    }
    // Interleave classes (a1, b1, c1, d1, a2, ...) so every switch gets a mix.
    let mut sensors: Vec<(usize, String)> = Vec::new();
    let maxc = *counts.iter().max().unwrap();
    for k in 1..=maxc {
        for (ci, c) in CLASSES.iter().enumerate() {
            if k <= counts[ci] {
                sensors.push((ci, format!("{}{k}", c.letter)));
            }
        }
    }

    // ---- topology ----
    let ns = p.switches as usize;
    let mut names: Vec<String> = (1..=ns).map(|i| format!("sw{i}")).collect();
    let mut next_port = vec![1usize; ns];
    let mut take_port = |sw: usize| -> String {
        let s = format!("p{}", next_port[sw]);
        next_port[sw] += 1;
        s
    };
    let mut links = Vec::new();
    let mut trunk = |a: usize, b: usize, take: &mut dyn FnMut(usize) -> String| {
        let (pa, pb) = (take(a), take(b));
        links.push((a, pa, b, pb, format!("t{}_{}", a + 1, b + 1), 5.0e-8));
    };
    match p.topology {
        Topology::Star => (1..ns).for_each(|i| trunk(0, i, &mut take_port)),
        Topology::Line => (1..ns).for_each(|i| trunk(i - 1, i, &mut take_port)),
        Topology::Ring => {
            (1..ns).for_each(|i| trunk(i - 1, i, &mut take_port));
            if ns >= 3 {
                trunk(ns - 1, 0, &mut take_port);
            }
        }
        Topology::Tree => (1..ns).for_each(|i| trunk((i - 1) / 2, i, &mut take_port)),
    }
    let mut attach =
        |name: String, sw: usize, prop: f64, names: &mut Vec<String>, links: &mut Vec<_>| {
            let idx = names.len();
            names.push(name.clone());
            let port = take_port(sw);
            links.push((idx, "eth".to_string(), sw, port, format!("l{name}"), prop));
            idx
        };
    // The k-th sensor of every class goes to switch (k-1) mod N (NetSensorsRef layout).
    let mut sensor_ix = Vec::new();
    for (_, name) in &sensors {
        let k: usize = name[1..].parse().unwrap_or(1);
        sensor_ix.push(attach(
            name.clone(),
            (k - 1) % ns,
            2.5e-8,
            &mut names,
            &mut links,
        ));
    }
    let mut ecu_ix = Vec::new();
    for j in 0..p.ecus as usize {
        ecu_ix.push(attach(
            format!("ecu{}", j + 1),
            j % ns,
            1.0e-8,
            &mut names,
            &mut links,
        ));
    }
    let act_ix = attach("act1".into(), ns - 1, 1.5e-8, &mut names, &mut links);
    let graph = Graph { names, links };
    let ports_needed = next_port.iter().max().copied().unwrap_or(1) - 1;
    let bridge_ports = ports_needed.max(8);

    // ---- streams ----
    let controller = if p.ecus >= 2 { 1 } else { 0 };
    let fusion: Vec<usize> = (0..p.ecus as usize)
        .filter(|j| *j != controller || p.ecus == 1)
        .collect();
    struct St {
        name: String,
        from: usize,
        to: usize,
        control: bool,
    }
    let mut streams = Vec::new();
    let mut fi = 0;
    for (k, (ci, name)) in sensors.iter().enumerate() {
        let control = CLASSES[*ci].letter == 'c';
        let to = if control {
            ecu_ix[controller]
        } else {
            let e = ecu_ix[fusion[fi % fusion.len()]];
            fi += 1;
            e
        };
        streams.push(St {
            name: format!("s{name}"),
            from: sensor_ix[k],
            to,
            control,
        });
    }
    let has_control = sensors.iter().any(|(ci, _)| CLASSES[*ci].letter == 'c');

    // ---- text ----
    let mut o = String::new();
    let w = &mut o;
    let _ = writeln!(w, "/*");
    let _ = writeln!(
        w,
        " * {} - generated by `rsysdsl net-config`: {} sensors (mix A:B:C:D = {}:{}:{}:{}), {} switch(es) ({:?}),",
        p.package, p.sensors, p.mix[0], p.mix[1], p.mix[2], p.mix[3], p.switches, p.topology
    );
    let _ = writeln!(
        w,
        " * {} ECU(s), IP {:?}, phases {:?}, bridges {}. Every value is an editable model value.",
        p.ecus, p.ip, p.phases, p.bridge_kind
    );
    let _ = writeln!(w, " */");
    let _ = writeln!(w, "package {} {{", p.package);
    for imp in ["ScalarValues", "ISQ", "SI", "SysmlStdNet"] {
        let _ = writeln!(w, "    private import {imp}::*;");
    }
    let _ = writeln!(w);
    let _ = writeln!(w, "    abstract part def SensorBase :> NetworkedSensor {{");
    let _ = writeln!(w, "        attribute :>> release {{");
    let _ = writeln!(w, "            :>> phase default 0.0 [s];");
    let _ = writeln!(w, "            :>> activeFraction default 0.9;");
    let pat = p.pattern.as_deref().unwrap_or("perLineBurst");
    let _ = writeln!(w, "            :>> pattern default TxPattern::{pat};");
    let _ = writeln!(w, "        }}");
    let _ = writeln!(w, "        attribute :>> packetization {{");
    let _ = writeln!(w, "            :>> ipVersion default IpVersion::ipv4;");
    let _ = writeln!(w, "            :>> mtu default 1500.0 [B];");
    let _ = writeln!(w, "            :>> vlanTagged default true;");
    let _ = writeln!(w, "            :>> pcp default 4;");
    let _ = writeln!(w, "        }}");
    let _ = writeln!(w, "        part :>> clock {{");
    let _ = writeln!(
        w,
        "            :>> timestampPoint default TimestampPoint::phy;"
    );
    let _ = writeln!(w, "            :>> timestampResolution default 8.0E-9 [s];");
    let _ = writeln!(w, "            :>> nominalDriftPpm default 30.0;");
    let _ = writeln!(w, "        }}");
    let _ = writeln!(w, "    }}");
    for (ci, c) in CLASSES.iter().enumerate() {
        if counts[ci] == 0 {
            continue;
        }
        let v6 = match p.ip {
            IpMode::V4 => false,
            IpMode::V6 => true,
            IpMode::Mixed => c.v6_default,
        };
        let _ = writeln!(w, "    part def {} :> SensorBase {{", c.def);
        let _ = writeln!(w, "        doc /* {} */", c.doc);
        let _ = writeln!(w, "        :>> frameRate = {} [Hz];", real(c.fps));
        let _ = writeln!(w, "        :>> avgDataRate = {} [bit/s];", c.rate);
        let _ = writeln!(
            w,
            "        attribute :>> release {{ :>> period = {} [s]; :>> linesPerFrame = {}; }}",
            c.period_txt, c.lines
        );
        let mut pk = format!(":>> udpPayloadPerDatagram = {} [B];", c.payload);
        if v6 {
            pk = format!(":>> ipVersion = IpVersion::ipv6; {pk}");
        }
        if let Some(pcp) = c.pcp {
            pk.push_str(&format!(" :>> pcp = {pcp};"));
        }
        let _ = writeln!(w, "        attribute :>> packetization {{ {pk} }}");
        let _ = writeln!(
            w,
            "        port :>> eth {{ :>> linkSpeed = {} [bit/s]; }}",
            c.speed
        );
        let _ = writeln!(w, "    }}");
    }
    let _ = writeln!(w, "    part def TsnBridge :> Bridge {{");
    let _ = writeln!(
        w,
        "        doc /* {bridge_ports}-port 1 GbE bridge, strict priority, 8 queues, shared buffer. */"
    );
    let _ = writeln!(w, "        :>> kind = BridgeKind::{};", p.bridge_kind);
    let _ = writeln!(
        w,
        "        :>> forwarding = ForwardingMode::storeAndForward;"
    );
    let _ = writeln!(w, "        :>> sharedBuffer = 1.0E6 [B];");
    for i in 1..=bridge_ports {
        let _ = writeln!(w, "        port p{i} :> ports;");
    }
    let _ = writeln!(w, "    }}");
    let _ = writeln!(w, "    part def Ecu :> ControlEcu {{");
    let _ = writeln!(w, "        doc /* Sensor fusion and control computer. */");
    let _ = writeln!(w, "        :>> cores = 4;");
    let _ = writeln!(
        w,
        "        port :>> eth {{ :>> linkSpeed = 1.0E9 [bit/s]; }}"
    );
    let _ = writeln!(w, "    }}");
    let _ = writeln!(w, "    part def SteeringActuator :> Actuator {{");
    let _ = writeln!(
        w,
        "        doc /* Steering actuator; safe state on command timeout. */"
    );
    let _ = writeln!(w, "        :>> commandTimeout = 0.1 [s];");
    let _ = writeln!(w, "        :>> responseTime = 0.005 [s];");
    let _ = writeln!(
        w,
        "        port :>> eth {{ :>> linkSpeed = 100.0E6 [bit/s]; }}"
    );
    let _ = writeln!(w, "    }}");
    let _ = writeln!(w);
    let _ = writeln!(w, "    part {} {{", p.system);
    let _ = writeln!(
        w,
        "        doc /* Generated configuration; the simulator and `net-check` take this part as input. */"
    );
    let mut rng = Rng::for_path(p.seed, "net-config.phases");
    let n_sensors = sensors.len().max(1);
    for (k, (ci, name)) in sensors.iter().enumerate() {
        let c = &CLASSES[*ci];
        let phase = match p.phases {
            Phases::Coherent => 0.0,
            Phases::Staggered => (k as f64 / n_sensors as f64) * c.period,
            Phases::Random => (rng.unit() * c.period * 1e6).floor() * 1e-6,
        };
        if phase == 0.0 {
            let _ = writeln!(w, "        part {name} : {};", c.def);
        } else {
            let _ = writeln!(
                w,
                "        part {name} : {} {{ attribute :>> release {{ :>> phase = {} [s]; }} }}",
                c.def,
                real((phase * 1e6).round() * 1e-6)
            );
        }
    }
    for i in 1..=ns {
        let _ = writeln!(w, "        part sw{i} : TsnBridge;");
    }
    for j in 1..=p.ecus {
        let role = if j == 1 {
            "Grandmaster and sensor fusion."
        } else if j as usize == controller + 1 {
            "Closed-loop controller."
        } else {
            "Sensor fusion."
        };
        let _ = writeln!(
            w,
            "        part ecu{j} : Ecu {{ doc /* {role} */ :>> isGrandmasterCapable = {}; }}",
            j == 1
        );
    }
    let _ = writeln!(w, "        part act1 : SteeringActuator;");
    let _ = writeln!(w);
    let _ = writeln!(w, "        part gptp : GptpDomain {{");
    let _ = writeln!(w, "            attribute :>> profile {{");
    let _ = writeln!(w, "                :>> logSyncInterval = -3;");
    let _ = writeln!(w, "                :>> logPdelayReqInterval = 0;");
    let _ = writeln!(w, "                :>> bmcaEnabled = false;");
    let _ = writeln!(w, "                :>> ptpPcp = 7;");
    let _ = writeln!(w, "            }}");
    let _ = writeln!(w, "            ref :>> grandmaster = ecu1.clock;");
    let _ = writeln!(w, "        }}");
    let _ = writeln!(w);
    for (a, pa, b, pb, name, prop) in &graph.links {
        let _ = writeln!(
            w,
            "        interface {name} : EthLink connect {}.{pa} to {}.{pb} {{ attribute :>> propagationDelay = {} [s]; }}",
            graph.names[*a],
            graph.names[*b],
            real(*prop)
        );
    }
    let _ = writeln!(w);
    let mut allocs = Vec::new();
    for s in &streams {
        let (crit, dl) = if s.control {
            ("control", "0.005")
        } else {
            ("sensing", "0.02")
        };
        let _ = writeln!(
            w,
            "        #stream flow {} of UdpDatagram from {}.eth to {}.eth {{ :>> criticality = Criticality::{crit}; :>> deadline = {dl} [s]; }}",
            s.name, graph.names[s.from], graph.names[s.to]
        );
        let path = graph
            .path(s.from, s.to)
            .ok_or_else(|| format!("no path for {}", s.name))?;
        allocs.push((s.name.clone(), path));
    }
    let ctl = ecu_ix[controller];
    let _ = writeln!(
        w,
        "        #stream flow cmd of UdpDatagram from {}.eth to act1.eth {{",
        graph.names[ctl]
    );
    let _ = writeln!(w, "            :>> criticality = Criticality::control;");
    let _ = writeln!(w, "            :>> deadline = 0.001 [s];");
    let _ = writeln!(w, "            :>> bytesPerFrame = 64.0 [B];");
    let _ = writeln!(
        w,
        "            attribute :>> release {{ :>> period = 0.033333 [s]; :>> phase = 0.005 [s]; :>> pattern = TxPattern::singleBurst; }}"
    );
    let _ = writeln!(
        w,
        "            attribute :>> packetization {{ :>> pcp = 6; }}"
    );
    let _ = writeln!(w, "        }}");
    allocs.push((
        "cmd".into(),
        graph.path(ctl, act_ix).ok_or("no path for cmd")?,
    ));
    let _ = writeln!(w);
    for (s, path) in &allocs {
        let line: Vec<String> = path
            .iter()
            .map(|li| format!("allocate {s} to {};", graph.links[*li].4))
            .collect();
        let _ = writeln!(w, "        {}", line.join(" "));
    }
    if has_control {
        let inputs: Vec<&str> = sensors
            .iter()
            .filter(|(ci, _)| CLASSES[*ci].letter == 'c')
            .map(|(_, n)| n.as_str())
            .collect();
        let inputs = if inputs.len() == 1 {
            inputs[0].to_string()
        } else {
            format!("({})", inputs.join(", "))
        };
        let _ = writeln!(w);
        let _ = writeln!(w, "        part steering : ControlLoop {{");
        let _ = writeln!(w, "            :>> samplePeriod = 0.033333 [s];");
        let _ = writeln!(
            w,
            "            :>> executionModel = ExecutionModel::timeTriggered;"
        );
        let _ = writeln!(w, "            :>> delayCompensation = true;");
        let _ = writeln!(w, "            :>> maxInputAge = 0.05 [s];");
        let _ = writeln!(w, "            ref :>> controller = {};", graph.names[ctl]);
        let _ = writeln!(w, "            ref :>> inputs = {inputs};");
        let _ = writeln!(w, "            ref :>> outputs = act1;");
        let _ = writeln!(w, "        }}");
    }
    let _ = writeln!(w);
    let _ = writeln!(w, "        satisfy SyncWithin1us by gptp;");
    if has_control {
        let _ = writeln!(w, "        satisfy ControlStreamsOnTime by steering;");
    }
    let _ = writeln!(w);
    let _ = writeln!(w, "        part sim : SimulationConfig {{");
    let _ = writeln!(w, "            :>> duration = {} [s];", real(p.duration_s));
    let _ = writeln!(w, "            :>> warmup = {} [s];", real(p.warmup_s));
    let _ = writeln!(w, "            :>> seed = {};", p.seed);
    let _ = writeln!(
        w,
        "            :>> traceLevel = TraceLevel::{};",
        p.trace_level
    );
    let _ = writeln!(
        w,
        "            :>> traceSampleInterval = {} [s];",
        real(p.trace_sample_interval_s)
    );
    let _ = writeln!(w, "        }}");
    let _ = writeln!(w, "    }}");
    let _ = writeln!(w);
    let _ = writeln!(w, "    requirement SyncWithin1us : SyncAccuracy {{");
    let _ = writeln!(
        w,
        "        doc /* All slaves within 1 us of the grandmaster after the warmup. */"
    );
    let _ = writeln!(w, "        :>> maxOffset = 1.0E-6 [s];");
    let _ = writeln!(w, "        :>> settleTime = {} [s];", real(p.warmup_s));
    let _ = writeln!(w, "    }}");
    if has_control {
        let _ = writeln!(
            w,
            "    requirement ControlStreamsOnTime : StreamDeadline {{"
        );
        let _ = writeln!(
            w,
            "        doc /* Control streams meet their deadline with at most 1e-6 frame loss. */"
        );
        let _ = writeln!(w, "        :>> maxLossRatio = 1.0E-6;");
        let _ = writeln!(w, "    }}");
    }
    let _ = writeln!(w, "}}");
    Ok(o)
}

#[cfg(test)]
mod tests {
    use super::real;

    #[test]
    fn real_literals() {
        assert_eq!(real(2.5e-8), "2.5E-8");
        assert_eq!(real(0.0125), "0.0125");
        assert_eq!(real(10.0), "10.0");
        assert_eq!(real(1e9), "1.0E9");
        assert_eq!(real(0.0), "0.0");
    }
}
