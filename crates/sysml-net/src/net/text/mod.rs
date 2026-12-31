//! `net Name { ... }`: a [`Network`] as a short text, by itself in a `.net` file or beside the
//! packages of a `.msysml` file. The language is in `docs/MSYSML.md`.
//!
//! The text becomes the same [`Network`] as a Rust model, and [`Network::to_sysml`] writes it as
//! SysML: there is no second form of a network that could lose a value on the way. A word that
//! the language does not have is an error, never a default.

mod line;
mod node;
mod traffic;

use std::collections::BTreeMap;

use super::*;
use crate::check::{check_all, Finding, Severity};
use line::{statements, Line, Statement};

/// Read a network. An error begins with `line N: `.
///
/// ```
/// let net = sysml_net::net::text::parse(
///     "net Lab {
///        sensor cam [eth: 1 Gbps]
///        ecu host [eth: 1 Gbps]
///        link cable cam.eth <-> host.eth delay 20 ns
///        stream video cam.eth -> host.eth { bytes 40000; period 33 ms }
///      }",
/// )
/// .unwrap();
/// assert_eq!(net.streams[0].talker, "cam.eth");
/// ```
pub fn parse(text: &str) -> Result<Network, String> {
    let all = statements(text)?;
    let (first, more) = all.split_first().ok_or("empty network definition")?;
    let mut line = first.read();
    if !line.take("net") {
        return Err(line.error("expected `net Name {`"));
    }
    let mut net = Network::new(&line.name("network name after `net`")?);
    line.end()?;
    if first.body.is_none() {
        return Err(line.error("expected `{` after the network's name"));
    }
    if let Some(extra) = more.first() {
        return Err(extra.read().error("nothing may follow the network's `}`"));
    }
    let mut later = Later::default();
    for statement in first.body() {
        read(statement, &mut net, &mut later)?;
    }
    later.finish(&mut net)?;
    Ok(net)
}

/// [`parse`], and what the network check finds that the text does not allow. Notes are left out.
pub fn check(text: &str) -> Result<(Network, Vec<Finding>), String> {
    let net = parse(text)?;
    let (mut findings, _) = check_all(&net.to_spec()?);
    findings.retain(|f| f.allowed.is_none() && f.severity != Severity::Info);
    Ok((net, findings))
}

/// What can be settled only when the whole text is read.
#[derive(Default)]
struct Later {
    /// Each name and where it was given.
    names: BTreeMap<String, usize>,
    /// `gptp kp .. ki ..`: the servo of every clock.
    kp: Option<f64>,
    ki: Option<f64>,
    /// `(line, node, port)` that must exist.
    ends: Vec<(usize, String, Option<String>)>,
    /// `(line, stream)` that must exist.
    streams: Vec<(usize, String)>,
    /// The line of each pipeline, and what starts it.
    triggers: Vec<(usize, String)>,
    /// The line of each service, and its subscribers.
    subscribers: Vec<(usize, Vec<String>)>,
}

fn read(s: &Statement, net: &mut Network, later: &mut Later) -> Result<(), String> {
    let mut line = s.read();
    let word = line.word().unwrap_or_default().to_string();
    let kind = match word.as_str() {
        "sensor" => ImportedDevice::Sensor(Sensor::default()),
        "ecu" => ImportedDevice::Ecu(Ecu::default()),
        "mcu" => ImportedDevice::Mcu(Mcu::default()),
        "actuator" => ImportedDevice::Actuator(Actuator::default()),
        "station" => ImportedDevice::Station(EndStation::default()),
        "bridge" | "switch" => ImportedDevice::Bridge(Bridge::default()),
        "stream" => return traffic::stream(s, line, net, later),
        _ => {
            s.no_body()?;
            read_line(&word, &mut line, net, later)?;
            return line.end();
        }
    };
    node::read(s, line, kind, net, later)
}

fn read_line(
    word: &str,
    line: &mut Line,
    net: &mut Network,
    later: &mut Later,
) -> Result<(), String> {
    match word {
        "duration" => net.sim.duration_s = line.span("duration")?,
        "warmup" => net.sim.warmup_s = line.span("warmup")?,
        "seed" => net.sim.seed = line.whole("seed", 0, u64::MAX)?,
        "trace" => {
            let levels = [
                ("off", TraceLevel::Off),
                ("summary", TraceLevel::Summary),
                ("events", TraceLevel::Events),
                ("full", TraceLevel::Full),
            ];
            net.sim.trace_level = line.choice("trace level", &levels)?;
        }
        "gptp" => main_domain(line, &mut net.gptp, later)?,
        "sync_link" => net.gptp.sync_links.push(sync_link(line, later)?),
        "sync_domain" => net.other_domains.push(sync_domain(line, later)?),
        "link" => link(line, net, later)?,
        "req" => traffic::requirement(line, net, later)?,
        "mipi" => traffic::mipi(line, net, later)?,
        "pipeline" => traffic::pipeline(line, net, later)?,
        "service" => traffic::service(line, net, later)?,
        _ => {
            let known = "duration, warmup, seed, trace, gptp, sync_domain, sync_link, sensor, \
                         ecu, mcu, actuator, station, switch, bridge, link, stream, mipi, pipeline, \
                         service, req";
            return Err(line.unknown("network keyword", word, known));
        }
    }
    Ok(())
}

fn main_domain(line: &mut Line, gptp: &mut GptpDomain, later: &mut Later) -> Result<(), String> {
    while let Some(word) = line.word().map(str::to_string) {
        match word.as_str() {
            "domain" => gptp.profile.domain_number = line.whole("a domain", 0, 127)?,
            "grandmaster" => gptp.grandmaster = Some(later.node(line)?),
            "sync_interval" => {
                let s = line.time("sync_interval")?.0;
                let log = sysml_sim::math::log2(s).round() as i32;
                if s <= 0.0 || f64::powi(2.0, log) != s {
                    return Err(line.error(
                        "sync_interval is a power of two in seconds: 1 s, 500 ms, 250 ms, \
                         125 ms, 62.5 ms, 31.25 ms",
                    ));
                }
                gptp.profile.log_sync_interval = log;
            }
            "kp" => later.kp = Some(line.number("kp")?),
            "ki" => later.ki = Some(line.number("ki")?),
            _ => {
                return Err(line.unknown(
                    "word",
                    &word,
                    "domain, grandmaster, sync_interval, kp, ki",
                ))
            }
        }
    }
    Ok(())
}

/// `sync_link cable1 master host`: which end of a cable gives the time to the other.
fn sync_link(line: &mut Line, later: &mut Later) -> Result<GptpSyncLink, String> {
    let link = line.name("the name of a link")?;
    line.expect("master")?;
    Ok(GptpSyncLink {
        link,
        master: later.node(line)?,
        master_log_pdelay: None,
        slave_log_pdelay: None,
    })
}

fn sync_domain(line: &mut Line, later: &mut Later) -> Result<GptpDomain, String> {
    let mut domain = GptpDomain {
        name: later.new_name(line, "sync_domain name")?,
        ..GptpDomain::default()
    };
    while let Some(word) = line.word().map(str::to_string) {
        match word.as_str() {
            "domain" => domain.profile.domain_number = line.whole("a domain", 0, 127)?,
            "gm" => domain.grandmaster = Some(later.node(line)?),
            "log_sync" => domain.profile.log_sync_interval = line.whole("log_sync", -10, 10)?,
            _ => return Err(line.unknown("word", &word, "domain, gm, log_sync")),
        }
    }
    Ok(domain)
}

fn link(line: &mut Line, net: &mut Network, later: &mut Later) -> Result<(), String> {
    let name = later.new_name(line, "link name")?;
    line.take(":");
    let a = later.end(line)?;
    if !line.take("--") {
        line.expect("<->")?;
    }
    let b = later.end(line)?;
    let link = net.connect(&name, (&a.0, &a.1), (&b.0, &b.1));
    while let Some(word) = line.word().map(str::to_string) {
        match word.as_str() {
            "delay" => link.propagation_delay_s = line.span("delay")?,
            "allow" => link.allow.push(allow(line)?),
            _ => return Err(line.unknown("word", &word, "delay, allow")),
        }
    }
    Ok(())
}

/// `allow "check:reason"`
fn allow(line: &mut Line) -> Result<Allow, String> {
    let text = line.text("\"check:reason\"")?;
    text.parse()
        .map_err(|e: String| line.error(e.trim_end_matches("; ignored")))
}

impl Later {
    /// A name that nothing else of the network has.
    fn new_name(&mut self, line: &mut Line, what: &str) -> Result<String, String> {
        let name = line.name(what)?;
        match self.names.insert(name.clone(), line.line) {
            Some(first) => Err(line.error(format!("`{name}` is already the name in line {first}"))),
            None => Ok(name),
        }
    }

    /// A node that must exist.
    fn node(&mut self, line: &mut Line) -> Result<String, String> {
        let node = line.name("the name of a node")?;
        self.ends.push((line.line, node.clone(), None));
        Ok(node)
    }

    /// A `node.port` that must exist.
    fn end(&mut self, line: &mut Line) -> Result<(String, String), String> {
        let (node, port) = line.end_point()?;
        let end = (line.line, node.clone(), Some(port.clone()));
        self.ends.push(end);
        Ok((node, port))
    }

    fn finish(self, net: &mut Network) -> Result<(), String> {
        for (line, node, port) in &self.ends {
            let part = net.node(node);
            let part = part.ok_or_else(|| format!("line {line}: there is no node `{node}`"))?;
            let (ports, _) = part.device().ports_and_clock();
            let names: Vec<_> = ports.iter().map(|p| p.name.as_str()).collect();
            if let Some(port) = port.as_ref().filter(|p| !names.contains(&p.as_str())) {
                let names = names.join(", ");
                return Err(format!(
                    "line {line}: `{node}` has no port `{port}`; it has {names}"
                ));
            }
        }
        for (line, stream) in &self.streams {
            if !net.streams.iter().any(|s| s.name == *stream) {
                return Err(format!("line {line}: there is no stream `{stream}`"));
            }
        }
        for node in &mut net.nodes {
            let (_, clock) = node.part.device_mut().ports_and_clock();
            clock.servo.kp = self.kp.unwrap_or(clock.servo.kp);
            clock.servo.ki = self.ki.unwrap_or(clock.servo.ki);
        }
        traffic::start_pipelines(net, &self.triggers)?;
        traffic::find_events(net, &self.subscribers)
    }
}
