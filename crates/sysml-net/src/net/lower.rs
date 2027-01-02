//! [`Network`] -> [`NetSpec`]: the same resolved specification [`crate::elaborate`] builds from
//! SysML, with the same warnings, so the simulator, `net-check` and the bounds see no difference.
//!
//! The order follows the elaborator: nodes and each node's ports sorted by name (its BTreeMap
//! order), links, streams and allocations, the gPTP domain, the simulation settings and the
//! requirements. Warnings are pushed in that same order, with the same `{system}.{element}`
//! context strings.

use super::*;
use crate::rules::is_vlan_id;
use crate::spec::{
    CableSpec, ControlLoopSpec, GptpSpec, LinkSpec, NetSpec, NodeKind, NodeSpec, PortSpec,
    RequirementSpec, ShaperSpec, SimSpec, StreamSpec, TrafficSpec,
};

impl Network {
    /// Lower the model into the simulator's resolved specification.
    ///
    /// Fails only on a model the simulator cannot index (two nodes with one name). Everything
    /// the elaborator reports as a warning is pushed to [`NetSpec::warnings`] instead.
    pub fn to_spec(&self) -> Result<NetSpec, String> {
        let order = self.sorted_nodes()?;
        let system = self.name.clone();
        let mut warnings = Vec::new();
        let nodes: Vec<NodeSpec> = order
            .iter()
            .map(|e| lower_node(e, &system, &mut warnings))
            .collect();
        let links = lower_links(&self.links, &nodes, &system, &mut warnings);
        let mut streams = lower_streams(&self.streams, &order, &nodes, &system, &mut warnings);
        allocate(&mut streams, &links, &self.streams, &system, &mut warnings);
        super::discovery::add_messages(&self.services, &nodes, &links, &mut streams)?;
        let gptp = Self::lower_gptp(&self.gptp, &nodes, &system, &mut warnings);
        let other_domains = self
            .other_domains
            .iter()
            .map(|g| Self::lower_gptp(g, &nodes, &system, &mut warnings))
            .collect();
        let sim = self.lower_sim();
        warnings.extend(self.open_loops(&system));
        let requirements = self.lower_requirements(&streams, &nodes);
        warnings.extend(self.drafts.iter().map(|d| d.warning()));
        let mut spec = NetSpec {
            system,
            nodes,
            links,
            streams,
            gptp,
            other_domains,
            sim,
            requirements,
            control_loops: self.lower_loops(),
            mipi_channels: self.mipi_channels.clone(),
            pipelines: self.pipelines.clone(),
            services: self.services.clone(),
            warnings,
            code_defaults: Vec::new(),
            findings: Vec::new(),
            checked: self.checked,
        };
        spec.findings = crate::check::check_config(&spec);
        Ok(spec)
    }

    /// By name, as the elaborator orders them (its parts are a BTreeMap) and as the warning
    /// lists them.
    fn lower_loops(&self) -> Vec<ControlLoopSpec> {
        let mut control_loops: Vec<ControlLoopSpec> = self
            .loops
            .iter()
            .map(|l| ControlLoopSpec {
                name: l.name.clone(),
                controller: l.controller.clone(),
                inputs: l.inputs.clone(),
                outputs: l.outputs.clone(),
                sample_period_s: l.sample_period_s,
                execution_model: match l.execution_model {
                    ExecutionModel::EventTriggered => "eventTriggered",
                    ExecutionModel::TimeTriggered => "timeTriggered",
                    ExecutionModel::LogicalExecutionTime => "logicalExecutionTime",
                }
                .into(),
                delay_compensation: l.delay_compensation,
                max_input_age_s: l.max_input_age_s,
            })
            .collect();
        control_loops.sort_by(|a, b| a.name.cmp(&b.name));
        control_loops
    }

    /// The control loops are simulated without their effect on what they control.
    fn open_loops(&self, system: &str) -> Option<String> {
        let mut names: Vec<&str> = self.loops.iter().map(|l| l.name.as_str()).collect();
        names.sort_unstable();
        (!names.is_empty()).then(|| {
            format!(
                "{system}: control loops ({}) are not closed yet (PLAN P4); their streams are simulated open-loop",
                names.join(", ")
            )
        })
    }

    /// The nodes sorted by name, as the elaborator indexes them. A repeated name is an error.
    fn sorted_nodes(&self) -> Result<Vec<&NodeEntry>, String> {
        let mut v: Vec<&NodeEntry> = self.nodes.iter().collect();
        v.sort_by(|a, b| a.name.cmp(&b.name));
        match v.windows(2).find(|p| p[0].name == p[1].name) {
            Some(p) => Err(format!("node `{}` is defined twice", p[0].name)),
            None => Ok(v),
        }
    }

    fn lower_gptp(
        g: &GptpDomain,
        nodes: &[NodeSpec],
        system: &str,
        w: &mut Vec<String>,
    ) -> GptpSpec {
        let gx = format!("{system}.{}", g.name);
        let named = g
            .grandmaster
            .as_ref()
            .map(|n| NetSpec::find_clock(nodes, n));
        if named == Some(None) {
            w.push(format!("{gx}.grandmaster does not name a network node"));
        }
        let first = nodes.iter().position(|n| n.grandmaster_capable);
        let grandmaster = named.flatten().or(first.map(|i| (i, 0)));
        if g.grandmaster.is_none() {
            let d = match grandmaster {
                Some((i, _)) => super::Draft {
                    path: format!("{gx}.grandmaster"),
                    value: nodes[i].name.clone(),
                    note: "the first grandmaster-capable node".into(),
                },
                None => super::Draft {
                    path: format!("{gx}.grandmaster"),
                    value: "none".into(),
                    note: "no node is grandmaster capable, so nothing is synchronized".into(),
                },
            };
            w.push(d.warning());
        }
        GptpSpec::resolve(g.clone(), grandmaster, &gx, w)
    }

    fn lower_sim(&self) -> SimSpec {
        let s = &self.sim;
        SimSpec {
            duration_s: s.duration_s,
            warmup_s: s.warmup_s,
            seed: s.seed,
            trace_level: s.trace_level,
            trace_sample_interval_s: s.trace_sample_interval_s,
        }
    }

    fn lower_requirements(
        &self,
        streams: &[StreamSpec],
        nodes: &[NodeSpec],
    ) -> Vec<RequirementSpec> {
        self.requirements
            .iter()
            .map(|r| match r.kind {
                RequirementKind::SyncAccuracy {
                    max_offset_s,
                    settle_time_s,
                } => RequirementSpec::SyncAccuracy {
                    id: r.id.clone(),
                    max_offset_s,
                    settle_time_s,
                    domain: self.domains().position(|d| d.name == r.by).unwrap_or(0),
                },
                RequirementKind::StreamDeadline { max_loss_ratio } => {
                    RequirementSpec::StreamDeadline {
                        id: r.id.clone(),
                        max_loss_ratio,
                        streams: covered_streams(&r.by, &self.loops, streams, nodes),
                        by: r.by.clone(),
                    }
                }
            })
            .collect()
    }
}

// ---------------------------------------------------------------------------------------------
// Nodes
// ---------------------------------------------------------------------------------------------

fn node_ix(nodes: &[NodeSpec], name: &str) -> Option<usize> {
    nodes.iter().position(|n| n.name == name)
}

fn lower_node(entry: &NodeEntry, system: &str, w: &mut Vec<String>) -> NodeSpec {
    let ctx = format!("{system}.{}", entry.name);
    let type_name = entry.part.type_name().to_string();
    let name = entry.name.as_str();
    match entry.part.device() {
        DeviceRef::Bridge(b) => lower_bridge(name, type_name, b, &ctx, w),
        DeviceRef::Sensor(s) => lower_station(
            name,
            type_name,
            NodeKind::Sensor,
            &s.station,
            Some(s),
            &ctx,
            w,
        ),
        DeviceRef::Ecu(e) => {
            let mut n = lower_station(name, type_name, NodeKind::Ecu, &e.station, None, &ctx, w);
            n.cores = e.cores;
            n
        }
        DeviceRef::Mcu(m) => {
            let mut n = lower_station(name, type_name, NodeKind::Mcu, &m.station, None, &ctx, w);
            n.cores = m.cores;
            n
        }
        DeviceRef::Actuator(a) => lower_station(
            name,
            type_name,
            NodeKind::Actuator,
            &a.station,
            None,
            &ctx,
            w,
        ),
        DeviceRef::Station(st) => {
            lower_station(name, type_name, NodeKind::EndStation, st, None, &ctx, w)
        }
    }
}

/// A bridge: its ports, then its forwarding and egress settings, then its clock. No host stack
/// and no NIC, so the host is the zeroed one the elaborator uses for a node without a stack.
fn lower_bridge(
    name: &str,
    type_name: String,
    b: &Bridge,
    ctx: &str,
    w: &mut Vec<String>,
) -> NodeSpec {
    let ports = sorted_ports(&b.ports)
        .into_iter()
        .map(|p| lower_port(p, &b.egress, ctx, w))
        .collect();
    let bridge = lower_bridge_settings(b, ctx, w);
    let clock = lower_clock(&b.clock, &format!("{ctx}.clock"), w);
    NodeSpec {
        name: name.into(),
        kind: NodeKind::Bridge,
        type_name,
        clock,
        ports,
        other_clocks: Vec::new(),
        time_domain: None,
        bridge: Some(bridge),
        host: HostStack::none(),
        processor: None,
        avg_data_rate_bps: None,
        frame_rate_hz: None,
        grandmaster_capable: b.grandmaster_capable,
        egress_shaper: None,
        nic: None,
        cores: None,
        gptp_relay: false,
        power: b.power,
    }
}

/// An end station (sensor, ECU, MCU, actuator or plain station): its ports, its NIC shaper,
/// then its clock. Only a sensor carries an average data rate and a frame rate.
fn lower_station(
    name: &str,
    type_name: String,
    kind: NodeKind,
    st: &EndStation,
    sensor: Option<&Sensor>,
    ctx: &str,
    w: &mut Vec<String>,
) -> NodeSpec {
    let mut ports = vec![st.eth.clone()];
    ports.extend(st.other_ports.iter().cloned());
    let ports = sorted_ports(&ports)
        .into_iter()
        .map(|p| lower_port(p, &st.egress, ctx, w))
        .collect();
    let egress_shaper = lower_shaper(st, sensor, ctx, w);
    let clock = lower_clock(&st.clock, &format!("{ctx}.clock"), w);
    let nic = Nic {
        shaping_rate_bps: None,
        shaping_burst_b: Nic::default().shaping_burst_b,
        ..st.nic
    };
    w.extend(crate::spec::nic_warnings(&nic, &format!("{ctx}.nic")));
    NodeSpec {
        name: name.into(),
        kind,
        type_name,
        clock,
        ports,
        other_clocks: sorted_clocks(&st.other_clocks)
            .into_iter()
            .map(|c| PortClock {
                clock: lower_clock(&c.clock, &format!("{ctx}.{}", c.name), w),
                ..c.clone()
            })
            .collect(),
        time_domain: st.time_domain.clone(),
        bridge: None,
        host: st.stack.clone(),
        processor: st.processor.clone(),
        avg_data_rate_bps: sensor.and_then(|s| s.avg_data_rate_bps),
        frame_rate_hz: sensor.and_then(|s| s.frame_rate_hz),
        grandmaster_capable: st.grandmaster_capable,
        egress_shaper,
        nic: Some(nic),
        cores: None,
        gptp_relay: st.gptp_relay,
        power: st.power,
    }
}

/// Further clocks in name order, like the ports.
fn sorted_clocks(clocks: &[PortClock]) -> Vec<&PortClock> {
    let mut v: Vec<&PortClock> = clocks.iter().collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// Ports in name order (the elaborator's BTreeMap order); a stable sort keeps duplicates in
/// model order.
fn sorted_ports(ports: &[EthPort]) -> Vec<&EthPort> {
    let mut v: Vec<&EthPort> = ports.iter().collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// The bridge without what its node holds, as [`NodeSpec::bridge`] says.
fn lower_bridge_settings(b: &Bridge, ctx: &str, w: &mut Vec<String>) -> Bridge {
    let shaper = b.egress.shaper;
    if shaper != ShaperKind::StrictPriority {
        w.push(format!(
            "{ctx}.egress.shaper = {}: only strictPriority is simulated yet",
            shaper.as_str()
        ));
    }
    if b.egress.preemption_enabled {
        w.push(format!(
            "{ctx}.egress.preemptionEnabled: 802.3br preemption is not simulated yet"
        ));
    }
    Bridge {
        clock: PtpClock::default(),
        grandmaster_capable: false,
        power: PowerSupply::default(),
        ports: Vec::new(),
        egress: Egress {
            pcp_to_queue: None,
            queue_capacity_b: None,
            cell_size_b: None,
            max_frames: None,
            ..b.egress.clone()
        },
        parser_depth_b: b.parser_depth_b.clamp(14, 65535),
        tcam: tcam_rules(b, ctx, w),
        management: b.management.clone().map(|m| SwitchManagement {
            live: Default::default(),
            ..m
        }),
        ..b.clone()
    }
}

/// The bridge's TCAM rules; a rule whose value and mask differ in length is dropped, and one
/// that reaches past the parser depth is kept but said never to match.
fn tcam_rules(b: &Bridge, ctx: &str, w: &mut Vec<String>) -> Vec<crate::spec::TcamRule> {
    let mut out = Vec::new();
    for r in &b.tcam {
        let rx = format!("{ctx}.tcam[{}]", r.name);
        if r.value.len() != r.mask.len() || r.value.is_empty() {
            w.push(format!(
                "{rx}: value and mask must be non-empty and of one length; rule ignored"
            ));
            continue;
        }
        let end = r.offset as usize + r.value.len();
        if end > b.parser_depth_b as usize {
            w.push(format!(
                "{rx}: matches bytes {}..{end}, beyond parserDepth = {} B; it never matches",
                r.offset, b.parser_depth_b
            ));
        }
        out.push(r.clone());
    }
    out
}

/// The model's port, resolved as [`PortSpec`] says. The node's egress setting wins over the
/// port's own PCP map.
fn lower_port(p: &EthPort, eg: &Egress, ctx: &str, w: &mut Vec<String>) -> PortSpec {
    let c = format!("{ctx}.{}", p.name);
    PortSpec {
        port: EthPort {
            vlans: lower_vlans(p, &c, w),
            native_vlan: EthPort::default().native_vlan,
            prefix_len: p.prefix_len.map(|v| v.min(128)),
            pcp_to_queue: Some(eg.pcp_to_queue.unwrap_or(p.queue_map())),
            live: Default::default(),
            ..p.clone()
        },
        queue_capacity_b: [eg.queue_capacity_b; 8],
        cell_size_b: eg.cell_size_b,
        max_frames: eg.max_frames,
    }
}

/// `vlans` with out-of-range IDs dropped (and said so); empty: the native VLAN.
fn lower_vlans(p: &EthPort, c: &str, w: &mut Vec<String>) -> Vec<u16> {
    let mut out = Vec::new();
    for &v in &p.vlans {
        if is_vlan_id(v) {
            out.push(v);
        } else {
            w.push(format!(
                "{c}.vlans: `{v}` is not a VLAN ID (1..4094); ignored"
            ));
        }
    }
    if out.is_empty() {
        out.push(p.native_vlan.clamp(1, 4094));
    }
    out
}

/// The NIC's egress token bucket, if it has one. A rate or burst that is not positive turns the
/// shaper off; a rate below the sensor's average data rate is reported.
fn lower_shaper(
    st: &EndStation,
    sensor: Option<&Sensor>,
    ctx: &str,
    w: &mut Vec<String>,
) -> Option<ShaperSpec> {
    let rate = st.nic.shaping_rate_bps?;
    let burst = st.nic.shaping_burst_b;
    let nx = format!("{ctx}.nic");
    let positive = rate > BitsPerSecond(0.0) && burst > Bytes(0.0);
    if !positive {
        w.push(format!(
            "{nx}: shapingRate and shapingBurst must be positive; the NIC is not shaped"
        ));
        return None;
    }
    if let Some(avg) = sensor
        .and_then(|s| s.avg_data_rate_bps)
        .filter(|&a| rate < a)
    {
        w.push(format!(
            "{nx}.shapingRate = {rate} bit/s is below avgDataRate = {avg} bit/s: the NIC queue grows without bound"
        ));
    }
    Some(ShaperSpec {
        rate_bps: rate,
        burst_b: burst,
    })
}

fn lower_clock(c: &PtpClock, cx: &str, w: &mut Vec<String>) -> PtpClock {
    if c.timestamp_point == TimestampPoint::Software {
        w.push(format!(
            "{cx}.timestampPoint = software: stack timestamping latency is not simulated yet; timestamps are taken at the MAC"
        ));
    }
    PtpClock {
        live: Default::default(),
        ..c.clone()
    }
}

// ---------------------------------------------------------------------------------------------
// Links
// ---------------------------------------------------------------------------------------------

fn lower_links(
    links: &[Link],
    nodes: &[NodeSpec],
    system: &str,
    w: &mut Vec<String>,
) -> Vec<LinkSpec> {
    let mut out = Vec::new();
    for l in links {
        let name = if l.name.is_empty() {
            format!("{}.{}->{}.{}", l.a.0, l.a.1, l.b.0, l.b.1)
        } else {
            l.name.clone()
        };
        let ctx = format!("{system}.{name}");
        let (Some(ai), Some(bi)) = (node_ix(nodes, &l.a.0), node_ix(nodes, &l.b.0)) else {
            w.push(format!("{ctx}: end is not a network node; link ignored"));
            continue;
        };
        let (Some(api), Some(bpi)) = (
            nodes[ai].ports.iter().position(|p| p.name == l.a.1),
            nodes[bi].ports.iter().position(|p| p.name == l.b.1),
        ) else {
            w.push(format!(
                "{ctx}: port `{}` or `{}` not found; link ignored",
                l.a.1, l.b.1
            ));
            continue;
        };
        out.push(LinkSpec {
            name,
            a: (ai, api),
            b: (bi, bpi),
            propagation_delay_s: l.propagation_delay_s,
            delay_asymmetry_s: l.delay_asymmetry_s,
            bit_error_rate: l.bit_error_rate,
            cable: CableSpec {
                connected_at_s: l.connected_at_s,
                disconnected_at_s: l.disconnected_at_s,
                reconnected_at_s: l.reconnected_at_s,
                link_up_time_s: l.link_up_time_s,
            },
            speed_bps: nodes[ai].ports[api]
                .link_speed_bps
                .min(nodes[bi].ports[bpi].link_speed_bps),
            allow: l.allow.clone(),
        });
    }
    out
}

/// Allocations attach to the lowered stream of the same name; a link name that is not a link
/// is reported.
fn allocate(
    streams: &mut [StreamSpec],
    links: &[LinkSpec],
    model: &[Stream],
    system: &str,
    w: &mut Vec<String>,
) {
    for s in model.iter().filter(|s| !s.allocated.is_empty()) {
        let Some(pos) = streams.iter().position(|x| x.name == s.name) else {
            continue;
        };
        for to in &s.allocated {
            match links.iter().position(|l| &l.name == to) {
                Some(li) => streams[pos].allocated_links.push(li),
                None => w.push(format!(
                    "{system}: allocate {} to {to}: `{to}` is not a link",
                    s.name
                )),
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Streams
// ---------------------------------------------------------------------------------------------

/// What a stream inherits from its talker when it does not give its own: a sensor's release,
/// packetization, average data rate and frame rate. Other nodes give none of these.
struct Talker<'a> {
    release: Option<&'a Release>,
    packetization: Option<&'a Packetization>,
    avg_data_rate_bps: Option<BitsPerSecond>,
    frame_rate_hz: Option<Hertz>,
}

fn talker_of(part: &dyn NetNode) -> Talker<'_> {
    match part.device() {
        DeviceRef::Sensor(s) => Talker {
            release: Some(&s.release),
            packetization: Some(&s.packetization),
            avg_data_rate_bps: s.avg_data_rate_bps,
            frame_rate_hz: s.frame_rate_hz,
        },
        _ => Talker {
            release: None,
            packetization: None,
            avg_data_rate_bps: None,
            frame_rate_hz: None,
        },
    }
}

impl Talker<'_> {
    /// What its data rate makes of one frame.
    fn bytes_per_frame(&self) -> Option<Bytes> {
        let fps = self.frame_rate_hz.filter(|fps| *fps > Hertz(0.0))?;
        Some(Bytes(self.avg_data_rate_bps?.0 / fps.0 / 8.0))
    }
}

/// The smallest size of a stream's frames, if they differ, and the largest.
fn frame_size(s: &Stream, t: &Talker) -> Result<(Option<Bytes>, Bytes), &'static str> {
    match (s.min_bytes_per_frame, s.max_bytes_per_frame) {
        (None, None) => s
            .bytes_per_frame
            .or_else(|| t.bytes_per_frame())
            .map(|b| (None, b))
            .ok_or("no bytesPerFrame and the talker has no avgDataRate/frameRate"),
        (Some(_), Some(_)) if s.bytes_per_frame.is_some() => {
            Err("either bytesPerFrame, or minBytesPerFrame and maxBytesPerFrame")
        }
        (Some(min), Some(max)) if min >= Bytes(1.0) && min <= max && max.is_finite() => {
            Ok((Some(min), max))
        }
        (Some(_), Some(_)) => Err("minBytesPerFrame must be from 1 B to maxBytesPerFrame"),
        _ => Err("minBytesPerFrame and maxBytesPerFrame go together"),
    }
}

fn lower_streams(
    model: &[Stream],
    order: &[&NodeEntry],
    nodes: &[NodeSpec],
    system: &str,
    w: &mut Vec<String>,
) -> Vec<StreamSpec> {
    let mut out = Vec::new();
    for s in model {
        let ctx = format!("{system}.{}", s.name);
        let ends = [&s.talker, &s.listener].map(|e| NetSpec::find_end(nodes, e));
        let ((ti, talker_port), (li, listener_port)) = match ends {
            [Ok(Some(t)), Ok(Some(l))] => (t, l),
            [Err(e), _] | [_, Err(e)] => {
                w.push(format!("{ctx}: {e}; stream not simulated"));
                continue;
            }
            _ => {
                w.push(format!("{ctx}: talker or listener is not a network node"));
                continue;
            }
        };
        let t = talker_of(order[ti].part.as_ref());
        let size = frame_size(s, &t);
        let own = s.release.clone();
        let mut release = own.or_else(|| t.release.cloned()).unwrap_or_default();
        let pk = s
            .packetization
            .clone()
            .or_else(|| t.packetization.cloned())
            .unwrap_or_default();
        if release.period_s.is_none() {
            if let Some(fps) = t.frame_rate_hz.filter(|f| *f > Hertz(0.0)) {
                release.period_s = Some(fps.period());
                w.push(
                    super::Draft {
                        path: format!("{ctx}.release.period"),
                        value: format!("{} s", fps.period()),
                        note: "one frame per period at the talker's frame rate".into(),
                    }
                    .warning(),
                );
            }
        }
        let no_period = "no release.period";
        let traffic = size.and_then(|size| traffic(&release, &pk, size).ok_or(no_period));
        let traffic = match traffic {
            Ok(traffic) => traffic,
            Err(why) => {
                w.push(format!("{ctx}: {why}; stream not simulated"));
                continue;
            }
        };
        out.push(StreamSpec {
            name: s.name.clone(),
            talker: ti,
            listener: li,
            talker_port,
            listener_port,
            criticality: s.criticality.as_str().into(),
            deadline_s: s.deadline_s,
            traffic,
            allocated_links: Vec::new(),
            broadcast: s.broadcast,
            join_at_s: s.join_at_s,
            leave_at_s: s.leave_at_s,
            group: s.group.clone().filter(|g| !g.is_empty()),
            group_mac: s.group_mac,
            udp_multicast_v4: s.udp_multicast_v4,
            discovery: None,
        });
    }
    out
}

/// The traffic of one stream with the elaborator's clamps; `None` without a positive period.
fn traffic(
    rel: &Release,
    pk: &Packetization,
    (min, bytes): (Option<Bytes>, Bytes),
) -> Option<TrafficSpec> {
    let period_s = rel.period_s.filter(|p| *p > Seconds(0.0))?;
    Some(TrafficSpec {
        period_s,
        phase_s: rel.phase_s,
        active_fraction: rel.active_fraction.clamp(1e-6, 1.0),
        pattern: rel.pattern,
        lines_per_frame: rel.lines_per_frame.max(1),
        ip_version: pk.ip_version,
        mtu_b: pk.mtu_b,
        udp_payload_b: pk.udp_payload_b.max(Bytes(1.0)),
        vlan_tagged: pk.vlan_tagged,
        vid: pk.vid,
        pcp: pk.pcp.min(7),
        dscp: pk.dscp.min(63),
        bytes_per_frame: bytes,
        min_bytes_per_frame: min,
    })
}

/// The lowered streams a requirement covers: a satisfying control loop covers its inputs to its
/// controller and its controller to its outputs; otherwise the satisfying stream itself.
pub(super) fn covered_streams(
    by: &str,
    loops: &[ControlLoop],
    streams: &[StreamSpec],
    nodes: &[NodeSpec],
) -> Vec<usize> {
    if let Some(lp) = loops.iter().find(|l| l.name == by) {
        return streams
            .iter()
            .enumerate()
            .filter(|(_, s)| s.discovery.is_none())
            .filter(|(_, s)| {
                let t = &nodes[s.talker].name;
                let l = &nodes[s.listener].name;
                (lp.inputs.contains(t) && *l == lp.controller)
                    || (*t == lp.controller && lp.outputs.contains(l))
            })
            .map(|(i, _)| i)
            .collect();
    }
    streams
        .iter()
        .position(|s| s.name == by)
        .into_iter()
        .collect()
}
