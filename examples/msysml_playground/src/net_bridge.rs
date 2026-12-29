//! Bridge between `.msysml`'s embedded `net { ... }` block (`sysml-micro::net_spec::NetSpec`)
//! and the live `sysml-net` discrete-event simulator running in browser WebAssembly.

use serde::Serialize;
use serde_json::json;
use sysml_ir::Severity;
use sysml_micro::net_spec::{
    BridgeKind as MicroBridgeKind, ForwardingMode as MicroForwarding, NetSpec, NodeKind, NodeSpec,
    PortSpec, RequirementSpec, TxPattern as MicroTxPattern,
};
use sysml_micro::MicroDiagnostic;
use sysml_net::net::{
    mbps, ms, Actuator, BitsPerSecond, Bridge, BridgeKind, Bytes, Dist, DistKind, Ecu, Egress,
    EndStation, EthPort, ForwardingMode, Mcu, Network, Packetization, PtpClock, Release,
    RequirementKind, Seconds, Sensor, SwitchManagement, TraceLevel, TxPattern,
};
use sysml_net::sim::LiveSim;
use sysml_net::view::LiveView;

/// Split a combined `.msysml` source into its `pkg` text (preserving exact line numbers by
/// blanking extracted lines) and an optional `(1-based start_line, raw_net_block)`.
pub fn split_msysml_and_net(src: &str) -> (String, Option<(usize, String)>) {
    let lines: Vec<&str> = src.lines().collect();
    let mut depth = 0usize;
    let mut net_range: Option<(usize, usize)> = None;

    for (idx, line) in lines.iter().enumerate() {
        let code = line.split("//").next().unwrap_or("");
        let trimmed = code.trim();
        if depth == 0 && net_range.is_none() && starts_net_block(trimmed) {
            let start = idx;
            let mut end = idx;
            let mut d = brace_delta(code);
            while d > 0 && end + 1 < lines.len() {
                end += 1;
                let inner = lines[end].split("//").next().unwrap_or("");
                d += brace_delta(inner);
            }
            net_range = Some((start, end));
            break;
        }
        depth = depth.saturating_add_signed(brace_delta(code));
    }

    let Some((start, end)) = net_range else {
        return (src.to_string(), None);
    };
    let mut msysml_lines = Vec::with_capacity(lines.len());
    for (idx, line) in lines.iter().enumerate() {
        if idx >= start && idx <= end {
            msysml_lines.push("");
        } else {
            msysml_lines.push(*line);
        }
    }
    let net_src = lines[start..=end].join("\n");
    (msysml_lines.join("\n"), Some((start + 1, net_src)))
}

fn starts_net_block(trimmed: &str) -> bool {
    let Some(rest) = trimmed.strip_prefix("net ") else {
        return false;
    };
    let mut parts = rest.split_whitespace();
    parts.next().is_some() && trimmed.contains('{')
}

fn brace_delta(code: &str) -> isize {
    let mut delta = 0isize;
    let mut in_str = false;
    for ch in code.chars() {
        if ch == '"' {
            in_str = !in_str;
            continue;
        }
        if !in_str {
            if ch == '{' {
                delta += 1;
            } else if ch == '}' {
                delta -= 1;
            }
        }
    }
    delta
}

/// Offset `"line N:"` inside a `net_dsl` error message to match the combined editor line number.
pub fn net_parse_diagnostic(err: &str, start_line: usize) -> MicroDiagnostic {
    let (line, problem) = if let Some(rest) = err.strip_prefix("line ") {
        if let Some((num, msg)) = rest.split_once(':') {
            let rel = num.trim().parse::<usize>().unwrap_or(1);
            (start_line + rel.saturating_sub(1), msg.trim().to_string())
        } else {
            (start_line, err.to_string())
        }
    } else {
        (start_line, err.to_string())
    };
    MicroDiagnostic {
        code: "net_syntax".into(),
        severity: Severity::Error,
        element: "net".into(),
        problem,
        fix: "fix the `net { ... }` syntax (see SDV lesson for valid node/link/stream/req directives)".into(),
        line: Some(line),
        col_start: None,
        col_end: None,
    }
}

fn make_port(p: &PortSpec) -> EthPort {
    EthPort {
        name: p.name.clone(),
        link_speed_bps: BitsPerSecond(p.link_speed_bps),
        vlans: if p.vlans.is_empty() {
            vec![p.native_vlan.max(1)]
        } else {
            p.vlans.clone()
        },
        native_vlan: p.native_vlan.max(1),
        ..EthPort::default()
    }
}

fn make_clock(n: &NodeSpec) -> PtpClock {
    PtpClock {
        drift_ppm: n.clock.drift_ppm,
        start_offset_s: n.clock.start_offset_s.map(Seconds),
        ..PtpClock::default()
    }
}

fn station_ports(n: &NodeSpec) -> (EthPort, Vec<EthPort>, Egress) {
    let mut ports: Vec<EthPort> = n.ports.iter().map(make_port).collect();
    if ports.is_empty() {
        ports.push(EthPort::default());
    }
    let eth_idx = ports.iter().position(|p| p.name == "eth").unwrap_or(0);
    let eth = ports.remove(eth_idx);
    let cap = n
        .ports
        .first()
        .and_then(|p| p.queue_capacity_b[0])
        .map(Bytes);
    let egress = Egress {
        queue_capacity_b: cap,
        ..Egress::default()
    };
    (eth, ports, egress)
}

fn make_management() -> SwitchManagement {
    SwitchManagement {
        background_period_s: Some(ms(20.0)),
        background_work: Dist {
            kind: DistKind::Uniform,
            mean: ms(1.5),
            spread: ms(0.5),
            ..Dist::default()
        },
        boot_time_s: Seconds(0.0),
        ..SwitchManagement::default()
    }
}

fn add_node(net: &mut Network, n: &NodeSpec, is_gm: bool) {
    let clock = make_clock(n);
    if let Some(b) = &n.bridge {
        let cap = n
            .ports
            .first()
            .and_then(|p| p.queue_capacity_b[0])
            .map(Bytes);
        let bridge = Bridge {
            kind: match b.kind {
                MicroBridgeKind::TimeAware => BridgeKind::TimeAware,
                MicroBridgeKind::Transparent => BridgeKind::Transparent,
            },
            forwarding: match b.forwarding {
                MicroForwarding::CutThrough => ForwardingMode::CutThrough,
                MicroForwarding::StoreAndForward => ForwardingMode::StoreAndForward,
            },
            shared_buffer_b: b.shared_buffer_b.map(Bytes),
            clock,
            grandmaster_capable: is_gm || n.grandmaster_capable,
            ports: n.ports.iter().map(make_port).collect(),
            egress: Egress {
                queue_capacity_b: cap,
                ..Egress::default()
            },
            management: (b.management_capacity_mps.is_some() || b.management.is_some())
                .then(make_management),
            ..Bridge::default()
        };
        net.add_node(&n.name, bridge);
        return;
    }
    let (eth, other_ports, egress) = station_ports(n);
    let station = EndStation {
        clock,
        grandmaster_capable: is_gm || n.grandmaster_capable,
        eth,
        other_ports,
        egress,
        ..EndStation::default()
    };
    match n.kind {
        NodeKind::Sensor => {
            net.add_node(
                &n.name,
                Sensor {
                    station,
                    ..Sensor::default()
                },
            );
        }
        NodeKind::Mcu => {
            net.add_node(
                &n.name,
                Mcu {
                    station,
                    ..Mcu::default()
                },
            );
        }
        NodeKind::Actuator => {
            net.add_node(
                &n.name,
                Actuator {
                    station,
                    ..Actuator::default()
                },
            );
        }
        NodeKind::EndStation => {
            net.add_node(&n.name, station);
        }
        _ => {
            net.add_node(
                &n.name,
                Ecu {
                    station,
                    ..Ecu::default()
                },
            );
        }
    }
}

/// Convert a parsed [`NetSpec`] into a live [`sysml_net::net::Network`].
pub fn net_spec_to_network(spec: &NetSpec) -> Result<Network, String> {
    let mut net = Network::new(&spec.system);
    net.sim.duration_s = Seconds(60.0);
    net.sim.warmup_s = Seconds(0.0);
    net.sim.seed = spec.seed;
    net.sim.trace_level = TraceLevel::Summary;
    net.gptp.name = spec.gptp.name.clone();
    net.gptp.grandmaster = spec.gptp.grandmaster.clone();
    net.gptp.profile.domain_number = spec.gptp.domain_number;
    net.gptp.profile.log_sync_interval = spec.gptp.log_sync_interval;

    let gm = spec.gptp.grandmaster.as_deref();
    for n in &spec.nodes {
        add_node(&mut net, n, gm == Some(n.name.as_str()));
    }
    for l in &spec.links {
        let link = net.connect(&l.name, (&l.a_node, &l.a_port), (&l.b_node, &l.b_port));
        link.propagation_delay_s = Seconds(l.delay_ab_s);
    }
    for s in &spec.streams {
        let st = net.stream(&s.name, &s.from_node, &s.to_node);
        st.bytes_per_frame = Some(Bytes(s.bytes_per_frame));
        st.deadline_s = s.deadline_s.map(Seconds);
        st.group = s.group.clone();
        st.broadcast = s.broadcast;
        st.release = Some(Release {
            period_s: Some(Seconds(s.period_s)),
            phase_s: Seconds(s.phase_s),
            active_fraction: s.active_fraction,
            pattern: match s.pattern {
                MicroTxPattern::Paced => TxPattern::Paced,
                MicroTxPattern::SingleBurst => TxPattern::SingleBurst,
                MicroTxPattern::PerLineBurst => TxPattern::PerLineBurst,
            },
            lines_per_frame: s.lines_per_frame,
        });
        st.packetization = Some(Packetization {
            vid: Some(s.vlan),
            pcp: s.pcp,
            vlan_tagged: true,
            udp_payload_b: Bytes(s.udp_payload_b),
            ..Packetization::default()
        });
    }
    for r in &spec.requirements {
        match r {
            RequirementSpec::SyncAccuracy {
                id,
                max_offset_s,
                settle_time_s,
            } => {
                net.satisfy(
                    id,
                    &spec.gptp.name,
                    RequirementKind::SyncAccuracy {
                        max_offset_s: Seconds(*max_offset_s),
                        settle_time_s: Seconds(*settle_time_s),
                    },
                );
            }
            RequirementSpec::StreamDeadline {
                id,
                stream,
                max_loss_ratio,
            } => {
                net.satisfy(
                    id,
                    stream,
                    RequirementKind::StreamDeadline {
                        max_loss_ratio: *max_loss_ratio,
                    },
                );
            }
            _ => {}
        }
    }
    Ok(net)
}

#[derive(Debug, Clone, Serialize)]
struct StreamMeta {
    name: String,
    from_node: String,
    to_node: String,
    vlan: u16,
    pcp: u8,
    bytes_per_frame: f64,
    period_s: f64,
    deadline_s: Option<f64>,
}

#[derive(Debug, Clone)]
struct OtaTarget {
    stream: String,
    src_node: String,
    src_port: String,
    vlan: u16,
    pcp: u8,
    dst_mac: [u8; 6],
    src_mac: [u8; 6],
}

fn find_ota_target(spec: &NetSpec, live: &LiveSim) -> Option<OtaTarget> {
    let s = spec
        .streams
        .iter()
        .min_by_key(|s| (s.pcp, if s.vlan == 400 { 0 } else { 1 }))?;
    let resolved = &live.sim().spec;
    let find_mac = |node: &str, port: &str| {
        resolved
            .nodes
            .iter()
            .find(|n| n.name == node)
            .and_then(|n| n.ports.iter().find(|p| p.name == port))
            .and_then(|p| p.mac)
    };
    let dst_mac = find_mac(&s.to_node, &s.to_port).unwrap_or([0xff; 6]);
    let src_mac = find_mac(&s.from_node, &s.from_port).unwrap_or([0x02, 0, 0, 0, 0, 1]);
    Some(OtaTarget {
        stream: s.name.clone(),
        src_node: s.from_node.clone(),
        src_port: s.from_port.clone(),
        vlan: s.vlan,
        pcp: s.pcp,
        dst_mac,
        src_mac,
    })
}

fn find_bottleneck(spec: &NetSpec) -> Option<(String, String, String, String, f64)> {
    let bridges: std::collections::HashSet<&str> = spec
        .nodes
        .iter()
        .filter(|n| n.bridge.is_some())
        .map(|n| n.name.as_str())
        .collect();
    let l = spec
        .links
        .iter()
        .find(|l| bridges.contains(l.a_node.as_str()) && bridges.contains(l.b_node.as_str()))
        .or_else(|| spec.links.first())?;
    let speed = spec
        .nodes
        .iter()
        .find(|n| n.name == l.a_node)
        .and_then(|n| n.port(&l.a_port))
        .map_or(1e9, |p| p.1.link_speed_bps);
    Some((
        l.a_node.clone(),
        l.a_port.clone(),
        l.b_node.clone(),
        l.b_port.clone(),
        speed,
    ))
}

fn build_ota_packet(t: &OtaTarget) -> std::sync::Arc<sysml_net::net::packet::Packet> {
    let mut frame = vec![0u8; 1518];
    frame[0..6].copy_from_slice(&t.dst_mac);
    frame[6..12].copy_from_slice(&t.src_mac);
    frame[12..14].copy_from_slice(&0x8100u16.to_be_bytes());
    let tci = ((t.pcp as u16) << 13) | (t.vlan & 0x0fff);
    frame[14..16].copy_from_slice(&tci.to_be_bytes());
    frame[16..18].copy_from_slice(&0x0800u16.to_be_bytes());
    std::sync::Arc::new(sysml_net::net::packet::Packet::whole(frame))
}

/// Active rolling `sysml-net` simulation session owned by the browser playground.
pub struct NetSession {
    spec: NetSpec,
    live: LiveSim,
    view: LiveView,
    ota_target: Option<OtaTarget>,
    bottleneck: Option<(String, String, String, String, f64)>,
    ota_active: bool,
    bottleneck_active: bool,
}

impl NetSession {
    /// Construct and statically check a live rolling network session from `spec`.
    pub fn from_spec(spec: NetSpec, start_line: usize) -> Result<Self, Vec<MicroDiagnostic>> {
        let net =
            net_spec_to_network(&spec).map_err(|e| vec![net_parse_diagnostic(&e, start_line)])?;
        let live = LiveSim::new(net).map_err(|e| vec![net_parse_diagnostic(&e, start_line)])?;
        let (findings, _) = live.check_network();
        let errors: Vec<MicroDiagnostic> = findings
            .into_iter()
            .filter(|f| f.allowed.is_none() && f.severity == sysml_net::check::Severity::Error)
            .map(|f| MicroDiagnostic {
                code: format!("net_{}", f.check),
                severity: Severity::Error,
                element: spec.system.clone(),
                problem: f.message,
                fix: "update the `net { ... }` definition to resolve the network check error"
                    .into(),
                line: Some(start_line),
                col_start: None,
                col_end: None,
            })
            .collect();
        if !errors.is_empty() {
            return Err(errors);
        }
        let view = LiveView::rolling(&live, 120);
        let ota_target = find_ota_target(&spec, &live);
        let bottleneck = find_bottleneck(&spec);
        Ok(Self {
            spec,
            live,
            view,
            ota_target,
            bottleneck,
            ota_active: false,
            bottleneck_active: false,
        })
    }

    pub fn initial_json(&self) -> serde_json::Value {
        let streams: Vec<StreamMeta> = self
            .spec
            .streams
            .iter()
            .map(|s| StreamMeta {
                name: s.name.clone(),
                from_node: s.from_node.clone(),
                to_node: s.to_node.clone(),
                vlan: s.vlan,
                pcp: s.pcp,
                bytes_per_frame: s.bytes_per_frame,
                period_s: s.period_s,
                deadline_s: s.deadline_s,
            })
            .collect();
        json!({
            "bundle": self.view.bundle(),
            "streams": streams,
            "ota_stream": self.ota_target.as_ref().map(|t| &t.stream),
            "bottleneck_link": self.bottleneck.as_ref().map(|(a, ap, b, bp, _)| format!("{a}.{ap} <-> {b}.{bp}")),
        })
    }

    fn inject_ota_frames(&mut self, buckets: usize) {
        let Some(target) = self.ota_target.clone() else {
            return;
        };
        let pkt = build_ota_packet(&target);
        let start_ns = (self.live.now_s() * 1e9) as u64;
        let span_ns = (buckets as f64 * self.view.bundle().dt_s * 1e9) as u64;
        // ~180 Mbps of real VLAN-400 PCP-1 frames across the stepped buckets.
        let count = (buckets * 600).min(1800);
        let step_ns = (span_ns / count.max(1) as u64).max(1);
        for k in 0..count {
            let at = start_ns + k as u64 * step_ns;
            let _ = self.live.inject_external(
                at,
                &target.src_node,
                &target.src_port,
                pkt.clone(),
                target.pcp,
            );
        }
    }

    pub fn step(&mut self, buckets: usize) -> Result<serde_json::Value, String> {
        let n = buckets.clamp(1, 20);
        let target = self.live.now_s() + n as f64 * self.view.bundle().dt_s;
        if target + 2.0 >= self.live.sim().duration_s() {
            self.live.edit(|net| {
                net.sim.duration_s = Seconds(target + 60.0);
                Ok(())
            })?;
        }
        if self.ota_active {
            self.inject_ota_frames(n);
        }
        let rows = self.view.advance(&mut self.live, n)?;
        self.live.trim_preview_samples();
        let now_s = self.live.now_s();
        let verdicts = self.live_verdicts(now_s, &rows);
        Ok(json!({
            "now_s": now_s,
            "rows": rows,
            "verdicts": verdicts,
            "ota_active": self.ota_active,
            "bottleneck_active": self.bottleneck_active,
        }))
    }

    pub fn reset(&mut self) -> Result<serde_json::Value, String> {
        let fresh = Self::from_spec(self.spec.clone(), 1).map_err(|d| {
            d.into_iter()
                .map(|x| x.problem)
                .collect::<Vec<_>>()
                .join("; ")
        })?;
        *self = fresh;
        Ok(self.initial_json())
    }

    pub fn set_ota_burst(&mut self, active: bool) -> Result<serde_json::Value, String> {
        self.ota_active = active;
        Ok(json!({
            "ota_active": active,
            "stream": self.ota_target.as_ref().map(|t| &t.stream),
        }))
    }

    pub fn set_bottleneck(&mut self, active: bool) -> Result<serde_json::Value, String> {
        let Some((a, ap, b, bp, base_speed)) = self.bottleneck.clone() else {
            return Ok(json!({"bottleneck_active": false}));
        };
        let speed = if active {
            mbps(40.0)
        } else {
            BitsPerSecond(base_speed)
        };
        self.live.edit(|net| {
            net.port_mut(&a, &ap)?.link_speed_bps = speed;
            net.port_mut(&b, &bp)?.link_speed_bps = speed;
            Ok(())
        })?;
        self.bottleneck_active = active;
        Ok(json!({"bottleneck_active": active, "speed_bps": speed.0}))
    }

    fn live_verdicts(
        &self,
        now_s: f64,
        rows: &[sysml_net::view::BucketRow],
    ) -> Vec<serde_json::Value> {
        let worst_offset_s = rows
            .iter()
            .flat_map(|r| r.offset_min_s.iter().zip(&r.offset_max_s))
            .fold(0.0f64, |acc, (&mn, &mx)| {
                acc.max((mn as f64).abs()).max((mx as f64).abs())
            });
        let mut out = Vec::new();
        for req in &self.spec.requirements {
            match req {
                RequirementSpec::SyncAccuracy {
                    id,
                    max_offset_s,
                    settle_time_s,
                } => {
                    let status = if now_s < *settle_time_s {
                        "SETTLING"
                    } else if worst_offset_s <= *max_offset_s {
                        "PASS"
                    } else {
                        "FAIL"
                    };
                    out.push(json!({
                        "id": id,
                        "status": status,
                        "measured": format!("{:.0} ns", worst_offset_s * 1e9),
                        "limit": format!("{:.0} ns", max_offset_s * 1e9),
                    }));
                }
                RequirementSpec::StreamDeadline {
                    id,
                    stream,
                    max_loss_ratio,
                } => {
                    let st = self.live.model().streams.iter().find(|s| s.name == *stream);
                    let dl = st.and_then(|s| s.deadline_s.map(|d| d.0));
                    let (rel, lost, max_lat) = st
                        .map(|s| (s.live.released, s.live.lost, s.live.max_latency_s))
                        .unwrap_or((0, 0, None));
                    let loss_ratio = if rel > 0 {
                        lost as f64 / rel as f64
                    } else {
                        0.0
                    };
                    let lat_ok = match (max_lat, dl) {
                        (Some(lat), Some(lim)) => lat <= lim,
                        _ => true,
                    };
                    let status = if rel == 0 {
                        "WAIT"
                    } else if loss_ratio <= *max_loss_ratio && lat_ok {
                        "PASS"
                    } else {
                        "FAIL"
                    };
                    let measured = match max_lat {
                        Some(lat) => format!("{:.2} ms ({lost} drop)", lat * 1e3),
                        None => format!("{lost} drop"),
                    };
                    let limit = dl
                        .map(|d| format!("{:.2} ms", d * 1e3))
                        .unwrap_or_else(|| "0 drop".into());
                    out.push(json!({
                        "id": id,
                        "status": status,
                        "measured": measured,
                        "limit": limit,
                    }));
                }
                _ => {}
            }
        }
        out
    }
}
