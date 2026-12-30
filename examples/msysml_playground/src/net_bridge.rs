//! The network of the page: the text's own [`Network`], as `rsysdsl net-sim` reads it, in the live
//! simulator. Only [`shown`] differs from the command line: the page runs on and keeps less.

use std::sync::Arc;

use serde_json::{json, Value};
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

/// The running network of the page.
pub struct NetSession {
    net: Network,
    live: LiveSim,
    view: LiveView,
    ota: Option<OtaTarget>,
    trunk: Option<Trunk>,
    ota_active: bool,
    bottleneck_active: bool,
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

    pub fn step(&mut self, buckets: usize) -> Result<Value, String> {
        let n = buckets.clamp(1, 20);
        let target = self.live.now_s() + n as f64 * self.view.bundle().dt_s;
        if target + 2.0 >= self.live.sim().duration_s() {
            self.live.edit(|net| {
                net.sim.duration_s = Seconds(target + AHEAD_S);
                Ok(())
            })?;
        }
        if self.ota_active {
            self.inject_ota_frames(n)?;
        }
        let rows = self.view.advance(&mut self.live, n)?;
        self.live.trim_preview_samples();
        Ok(json!({
            "now_s": self.live.now_s(),
            "rows": rows,
            "verdicts": self.live.verdicts(),
            "ota_active": self.ota_active,
            "bottleneck_active": self.bottleneck_active,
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
