//! The network of the page: the text's own [`Network`], as `rsysdsl net-sim` reads it, in the live
//! simulator. Only [`shown`] differs from the command line: the page runs on and keeps less.

use std::cell::RefCell;
use std::io::{self, Write};
use std::rc::Rc;
use std::sync::Arc;

use serde_json::{json, Value};
use sysml_net::capture::PcapNgWriter;
use sysml_net::feed::{FeedConfig, PcapNgFeeder};
use sysml_net::net::packet::Packet;
use sysml_net::net::{mbps, BitsPerSecond, Network, Seconds, TraceLevel};
use sysml_net::sim::LiveSim;
use sysml_net::spec::{NetSpec, StreamSpec};
use sysml_net::view::LiveView;

/// How far the run may go before its end is moved on, in seconds.
const AHEAD_S: f64 = 60.0;

/// `net` as the page runs it: without an end, and without a trace file.
pub fn shown(net: &Network) -> Network {
    let mut net = net.clone();
    net.sim.duration_s = Seconds(net.sim.warmup_s.0 + AHEAD_S);
    net.sim.trace_level = TraceLevel::Summary;
    net
}

struct OtaTarget {
    stream: String,
    node: String,
    port: String,
    pcp: u8,
    packet: Arc<Packet>,
}

/// The port that a stream leaves by or arrives at.
fn end(spec: &NetSpec, node: usize, port: Option<usize>) -> &sysml_net::net::EthPort {
    &spec.nodes[node].ports[port.unwrap_or(0)].port
}

/// The least important stream, and a full-size frame of it.
fn ota_target(spec: &NetSpec) -> Option<OtaTarget> {
    let pcp = |s: &StreamSpec| s.traffic.pcp;
    let s = spec.streams.iter().min_by_key(|s| pcp(s))?;
    let from = end(spec, s.talker, s.talker_port);
    let to = end(spec, s.listener, s.listener_port);
    let vlan = s.traffic.vid.unwrap_or(from.native_vlan);
    let tag = u16::from(pcp(s)) << 13 | vlan;
    let mut frame = vec![0u8; 1518];
    frame[..6].copy_from_slice(&to.mac.unwrap_or([0xff; 6]));
    frame[6..12].copy_from_slice(&from.mac.unwrap_or([2, 0, 0, 0, 0, 1]));
    frame[12..14].copy_from_slice(&[0x81, 0]);
    frame[14..16].copy_from_slice(&tag.to_be_bytes());
    frame[16..18].copy_from_slice(&[0x08, 0]);
    Some(OtaTarget {
        stream: s.name.clone(),
        node: spec.nodes[s.talker].name.clone(),
        port: from.name.clone(),
        pcp: pcp(s),
        packet: Arc::new(Packet::whole(frame)),
    })
}

/// Both ends of a link between two switches, or else of the first link, with their speeds.
type Trunk = [(String, String, BitsPerSecond); 2];

fn trunk(spec: &NetSpec) -> Option<Trunk> {
    let switch = |end: (usize, usize)| spec.nodes[end.0].bridge.is_some();
    let between = spec.links.iter().find(|l| switch(l.a) && switch(l.b));
    let link = between.or_else(|| spec.links.first())?;
    Some([link.a, link.b].map(|(node, port)| {
        let node = &spec.nodes[node];
        let port = &node.ports[port].port;
        (node.name.clone(), port.name.clone(), port.link_speed_bps)
    }))
}

/// Drainable byte buffer backing `PcapNgWriter` so hosts can stream captured chunks out of WASM.
struct SharedVecWriter(Rc<RefCell<Vec<u8>>>);

impl Write for SharedVecWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Active rolling `sysml-net` simulation session owned by the browser playground or CLI host.
pub struct NetSession {
    net: Network,
    live: LiveSim,
    view: LiveView,
    ota: Option<OtaTarget>,
    trunk: Option<Trunk>,
    ota_active: bool,
    bottleneck_active: bool,
    feeder: Option<PcapNgFeeder>,
    capture_buf: Option<Rc<RefCell<Vec<u8>>>>,
}

impl NetSession {
    pub fn new(net: Network) -> Result<Self, String> {
        let live = LiveSim::new(shown(&net))?;
        let spec = &live.sim().spec;
        Ok(Self {
            net,
            view: LiveView::rolling(&live, 120),
            ota: ota_target(spec),
            trunk: trunk(spec),
            ota_active: false,
            bottleneck_active: false,
            live,
            feeder: None,
            capture_buf: None,
        })
    }

    pub fn initial_json(&self) -> Value {
        let trunk = self.trunk.as_ref().map(|ends| {
            let [a, b] = ends
                .each_ref()
                .map(|(node, port, _)| format!("{node}.{port}"));
            format!("{a} <-> {b}")
        });
        json!({
            "bundle": self.view.bundle(),
            "streams": self.streams(),
            "ota_stream": self.ota.as_ref().map(|t| &t.stream),
            "bottleneck_link": trunk,
            "capture_paths": self.live.sim().capture_paths(),
        })
    }

    fn streams(&self) -> Vec<Value> {
        let spec = &self.live.sim().spec;
        let row = |s: &StreamSpec| {
            let packets = &s.traffic;
            json!({
                "name": s.name,
                "from_node": spec.nodes[s.talker].name,
                "to_node": spec.nodes[s.listener].name,
                "vlan": packets.vid,
                "pcp": packets.pcp,
                "deadline_s": s.deadline_s,
            })
        };
        spec.streams.iter().map(row).collect()
    }

    /// 600 frames of the target in each bucket.
    fn inject_ota_frames(&mut self, buckets: usize) -> Result<(), String> {
        let Some(target) = &self.ota else {
            return Ok(());
        };
        let begin = self.live.sim().now_ns();
        let span_ns = (buckets as f64 * self.view.bundle().dt_s * 1e9) as u64;
        let count = (buckets as u64 * 600).min(1800);
        for k in 0..count {
            let at = begin + k * (span_ns / count).max(1);
            let packet = target.packet.clone();
            (self.live).inject_external(at, &target.node, &target.port, packet, target.pcp)?;
        }
        Ok(())
    }

    pub fn feed_configure(&mut self, config_json: &str) -> Result<Value, String> {
        let mut config =
            FeedConfig::from_json(config_json).map_err(|e| format!("invalid feed config: {e}"))?;
        let now_ns = (self.live.now_s() * 1e9).round() as u64;
        config.t_anchor_ns = config.t_anchor_ns.max(now_ns);
        let feeder = PcapNgFeeder::new(config)?;
        if let Some(prev) = self.feeder.take() {
            for p in &prev.config().ports {
                let _ = self
                    .live
                    .set_port_external_mode(&p.node, &p.port, false, false);
            }
        }
        feeder.apply_port_modes(&mut self.live)?;
        feeder.attach_ptp_egress(&mut self.live);
        let stats = feeder.stats();
        self.feeder = Some(feeder);
        Ok(json!({ "active": true, "stats": stats }))
    }

    pub fn feed_push(&mut self, chunk: &[u8]) -> Result<Value, String> {
        let feeder = self
            .feeder
            .as_mut()
            .ok_or_else(|| "feed is not configured; call net_feed_configure first".to_string())?;
        let queued = feeder.push_bytes(chunk)?;
        Ok(json!({ "queued": queued, "stats": feeder.stats() }))
    }

    pub fn feed_eof(&mut self) -> Result<Value, String> {
        let feeder = self
            .feeder
            .as_mut()
            .ok_or_else(|| "feed is not configured".to_string())?;
        feeder.mark_eof();
        Ok(json!({ "eof": true, "stats": feeder.stats() }))
    }

    pub fn capture_start(&mut self, globs_json: &str) -> Result<Value, String> {
        let raw: Vec<String> = if globs_json.trim().is_empty() {
            Vec::new()
        } else {
            serde_json::from_str(globs_json)
                .map_err(|e| format!("invalid capture globs JSON: {e}"))?
        };
        let globs = if raw.is_empty() {
            vec!["*".to_string()]
        } else {
            raw
        };
        let buf = Rc::new(RefCell::new(Vec::new()));
        let writer = PcapNgWriter::new(SharedVecWriter(buf.clone())).map_err(|e| e.to_string())?;
        let matched = self.live.capture_ports(&globs, Box::new(writer));
        self.capture_buf = Some(buf);
        Ok(json!({ "ports": matched }))
    }

    pub fn capture_drain(&mut self) -> Vec<u8> {
        self.capture_buf
            .as_ref()
            .map(|b| std::mem::take(&mut *b.borrow_mut()))
            .unwrap_or_default()
    }

    pub fn capture_finish(&mut self) -> Result<Vec<u8>, String> {
        let _ = self.live.finish_capture().map_err(|e| e.to_string())?;
        let bytes = self.capture_drain();
        self.capture_buf = None;
        Ok(bytes)
    }

    pub fn step(&mut self, buckets: usize) -> Result<Value, String> {
        let n = buckets.clamp(1, 20);
        let dt_s = self.view.bundle().dt_s;
        let target = self.live.now_s() + n as f64 * dt_s;
        if target + 2.0 >= self.live.sim().duration_s() {
            self.live.edit(|net| {
                net.sim.duration_s = Seconds(target + AHEAD_S);
                Ok(())
            })?;
        }
        if self.ota_active {
            self.inject_ota_frames(n)?;
        }
        let mut rows = Vec::with_capacity(n);
        let mut feed_injected = 0usize;
        let mut feed_waiting = false;
        for _ in 0..n {
            let end_ns = (((self.view.filled() + 1) as f64 * dt_s) * 1e9).round() as u64;
            if let Some(feeder) = self.feeder.as_mut() {
                if end_ns > feeder.sim_horizon_ns() {
                    feed_waiting = true;
                    break;
                }
                feed_injected += feeder.drain_into(&mut self.live, end_ns)?;
            }
            rows.append(&mut self.view.advance(&mut self.live, 1)?);
        }
        self.live.trim_preview_samples();
        Ok(json!({
            "now_s": self.live.now_s(),
            "rows": rows,
            "verdicts": self.live.verdicts(),
            "ota_active": self.ota_active,
            "bottleneck_active": self.bottleneck_active,
            "feed_injected": feed_injected,
            "feed_waiting": feed_waiting,
            "feed_stats": self.feeder.as_ref().map(PcapNgFeeder::stats),
        }))
    }

    pub fn reset(&mut self) -> Result<Value, String> {
        *self = Self::new(self.net.clone())?;
        Ok(self.initial_json())
    }

    pub fn set_ota_burst(&mut self, active: bool) -> Result<Value, String> {
        self.ota_active = active;
        Ok(json!({
            "ota_active": active,
            "stream": self.ota.as_ref().map(|t| &t.stream),
        }))
    }

    pub fn set_bottleneck(&mut self, active: bool) -> Result<Value, String> {
        let Some(ends) = &self.trunk else {
            return Ok(json!({"bottleneck_active": false}));
        };
        self.live.edit(|net| {
            for (node, port, speed) in ends {
                let speed = if active { mbps(40.0) } else { *speed };
                net.port_mut(node, port)?.link_speed_bps = speed;
            }
            Ok(())
        })?;
        self.bottleneck_active = active;
        Ok(json!({"bottleneck_active": active}))
    }
}
