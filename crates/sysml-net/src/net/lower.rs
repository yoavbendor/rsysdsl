//! [`Network`] -> [`NetSpec`]: the same resolved specification [`crate::elaborate`] builds from
//! SysML, with the same warnings, so the simulator, `net-check` and the bounds see no difference.
//!
//! The order follows the elaborator: nodes and each node's ports sorted by name (its BTreeMap
//! order), links, streams and allocations, the gPTP domain, the simulation settings and the
//! requirements. Warnings are pushed in that same order, with the same `{system}.{element}`
//! context strings.

use super::*;
use crate::spec::{
    BridgeSpec, ClockSpec, ControlLoopSpec, GptpSpec, HostSpec, LinkSpec, NetSpec, NicSpec,
    NodeKind, NodeSpec, PortSpec, RequirementSpec, ServoSpec, ShaperSpec, SimSpec, StreamSpec,
    TrafficSpec,
};

/// Identity PCP -> queue map (`PCP p -> queue p`, queue 7 served first).
const IDENTITY_PCP: [u8; 8] = [0, 1, 2, 3, 4, 5, 6, 7];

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
        let gptp = self.lower_gptp(&nodes, &system, &mut warnings);
        let sim = self.lower_sim();
        if !self.loops.is_empty() {
            let mut names: Vec<&str> = self.loops.iter().map(|l| l.name.as_str()).collect();
            names.sort_unstable();
            warnings.push(format!(
                "{system}: control loops ({}) are not closed yet (PLAN P4); their streams are simulated open-loop",
                names.join(", ")
            ));
        }
        let requirements = self.lower_requirements(&streams, &nodes);
        warnings.extend(self.drafts.iter().map(|d| d.warning()));
        // By name, as the elaborator orders them (its parts are a BTreeMap) and as the warning
        // lists them.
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
        let mut spec = NetSpec {
            system,
            nodes,
            links,
            streams,
            gptp,
            sim,
            requirements,
            control_loops,
            warnings,
            code_defaults: Vec::new(),
            findings: Vec::new(),
        };
        spec.findings = crate::check::check_config(&spec);
        Ok(spec)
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

    fn lower_gptp(&self, nodes: &[NodeSpec], system: &str, w: &mut Vec<String>) -> GptpSpec {
        let g = &self.gptp;
        let p = &g.profile;
        let gx = format!("{system}.{}", g.name);
        let px = format!("{gx}.profile");
        let named = g.grandmaster.as_ref().map(|n| (n, node_ix(nodes, n)));
        if let Some((_, None)) = named {
            w.push(format!("{gx}.grandmaster does not name a network node"));
        }
        let grandmaster = named
            .and_then(|(_, ix)| ix)
            .or_else(|| nodes.iter().position(|n| n.grandmaster_capable));
        if g.grandmaster.is_none() {
            let d = match grandmaster {
                Some(i) => super::Draft {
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
        if p.bmca_enabled {
            w.push(format!(
                "{px}.bmcaEnabled: BMCA is not simulated yet; using the static grandmaster"
            ));
        }
        let spec = GptpSpec {
            name: g.name.clone(),
            grandmaster,
            sync_links: g.sync_links.clone(),
            log_sync_interval: p.log_sync_interval,
            log_pdelay_req_interval: p.log_pdelay_req_interval,
            sync_receipt_timeout: p.sync_receipt_timeout,
            allowed_lost_responses: p.allowed_lost_responses,
            neighbor_prop_delay_thresh_s: p.neighbor_prop_delay_thresh_s,
            bmca_enabled: p.bmca_enabled,
            two_step: p.two_step,
            ptp_pcp: p.ptp_pcp.min(7),
            domain_number: p.domain_number,
            as_capable_static: p.as_capable_static,
            nrr_window: p.neighbor_rate_ratio_window.max(2),
            ptp_epoch_s: g.ptp_epoch_s,
            utc_offset_s: g.current_utc_offset_s,
        };
        if !p.two_step {
            w.push(format!("{px}.twoStep = false: simulated as two-step"));
        }
        spec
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
    let bridge = bridge_spec(b, ctx, w);
    let clock = lower_clock(&b.clock, &format!("{ctx}.clock"), w);
    NodeSpec {
        name: name.into(),
        kind: NodeKind::Bridge,
        type_name,
        clock,
        ports,
        bridge: Some(bridge),
        host: HostSpec {
            tx_processing: Dist::default(),
            rx_processing: Dist::default(),
            reassembly_timeout_s: 0.0,
            reassembly_buffer_b: 0.0,
        },
        avg_data_rate_bps: None,
        frame_rate_hz: None,
        grandmaster_capable: b.grandmaster_capable,
        egress_shaper: None,
        nic: None,
        cores: None,
    }
}

/// An end station (sensor, ECU, actuator or plain station): its one port, its NIC shaper,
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
    let ports = vec![lower_port(&st.eth, &st.egress, ctx, w)];
    let egress_shaper = lower_shaper(st, sensor, ctx, w);
    let clock = lower_clock(&st.clock, &format!("{ctx}.clock"), w);
    let nic = NicSpec {
        tx_queues: st.nic.tx_queues,
        interrupt_coalescing_s: st.nic.interrupt_coalescing_s,
        hw_timestamping: st.nic.hw_timestamping,
    };
    w.extend(crate::spec::nic_warnings(&nic, &format!("{ctx}.nic")));
    NodeSpec {
        name: name.into(),
        kind,
        type_name,
        clock,
        ports,
        bridge: None,
        host: HostSpec {
            tx_processing: st.stack.tx_processing,
            rx_processing: st.stack.rx_processing,
            reassembly_timeout_s: st.stack.reassembly_timeout_s,
            reassembly_buffer_b: st.stack.reassembly_buffer_b,
        },
        avg_data_rate_bps: sensor.and_then(|s| s.avg_data_rate_bps),
        frame_rate_hz: sensor.and_then(|s| s.frame_rate_hz),
        grandmaster_capable: st.grandmaster_capable,
        egress_shaper,
        nic: Some(nic),
        cores: None,
    }
}

/// Ports in name order (the elaborator's BTreeMap order); a stable sort keeps duplicates in
/// model order.
fn sorted_ports(ports: &[EthPort]) -> Vec<&EthPort> {
    let mut v: Vec<&EthPort> = ports.iter().collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

fn bridge_spec(b: &Bridge, ctx: &str, w: &mut Vec<String>) -> BridgeSpec {
    let shaper = b.egress.shaper;
    if shaper != ShaperKind::StrictPriority {
        w.push(format!(
            "{ctx}.egress.shaper = {}: only strictPriority is simulated yet",
            shaper.as_str()
        ));
    }
    let cut_through = b.forwarding == ForwardingMode::CutThrough;
    if cut_through {
        w.push(format!(
            "{ctx}.forwarding = cutThrough: simulated as storeAndForward for now"
        ));
    }
    let preemption = b.egress.preemption_enabled;
    if preemption {
        w.push(format!(
            "{ctx}.egress.preemptionEnabled: 802.3br preemption is not simulated yet"
        ));
    }
    BridgeSpec {
        kind: b.kind,
        cut_through,
        fabric_latency: b.fabric_latency,
        shared_buffer_b: b.shared_buffer_b,
        shaper: shaper.as_str().into(),
        preemption,
        multicast_entries: b.multicast_entries,
        flood_unknown_multicast: b.unknown_multicast == UnknownMulticast::Flood,
        loop_protection: b.loop_protection,
        allow: b.allow.clone(),
        parser_depth_b: b.parser_depth_b.clamp(14, 65535),
        tcam: tcam_rules(b, ctx, w),
        tcam_only: b.tcam_only,
        l2: b.l2.clone(),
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

/// `port_spec` of the elaborator. The node's egress setting wins over the port's own PCP map.
fn lower_port(p: &EthPort, eg: &Egress, ctx: &str, w: &mut Vec<String>) -> PortSpec {
    let c = format!("{ctx}.{}", p.name);
    PortSpec {
        name: p.name.clone(),
        link_speed_bps: p.link_speed_bps,
        phy_tx_latency_s: p.phy_tx_latency_s,
        phy_rx_latency_s: p.phy_rx_latency_s,
        gptp_vlan: p.gptp_vlan,
        frame_size_limits: p.frame_size_limits,
        pcp_to_queue: eg.pcp_to_queue.or(p.pcp_to_queue).unwrap_or(IDENTITY_PCP),
        queue_capacity_b: [eg.queue_capacity_b; 8],
        mac: p.mac,
        ip: p.ip,
        prefix_len: p.prefix_len.map(|v| v.min(128)),
        vlans: lower_vlans(p, &c, w),
        allow: p.allow.clone(),
    }
}

/// `vlans` with out-of-range IDs dropped (and said so); empty: the native VLAN.
fn lower_vlans(p: &EthPort, c: &str, w: &mut Vec<String>) -> Vec<u16> {
    let mut out = Vec::new();
    for &v in &p.vlans {
        if (1..=4094).contains(&v) {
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
    if rate <= 0.0 || burst <= 0.0 {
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

fn lower_clock(c: &PtpClock, cx: &str, w: &mut Vec<String>) -> ClockSpec {
    if c.timestamp_point == TimestampPoint::Software {
        w.push(format!(
            "{cx}.timestampPoint = software: stack timestamping latency is not simulated yet; timestamps are taken at the MAC"
        ));
    }
    let s = &c.servo;
    ClockSpec {
        drift_bound_ppm: c.nominal_drift_ppm,
        drift_ppm: c.drift_ppm,
        initial_offset_s: c.start_offset_s,
        drift_wander_ppm_per_s: c.drift_wander_ppm_per_s,
        initial_offset_bound_s: c.initial_offset_s,
        timestamp_resolution_s: c.timestamp_resolution_s,
        timestamp_point: c.timestamp_point,
        timestamp_jitter: c.timestamp_jitter,
        servo: ServoSpec {
            kp: s.kp,
            ki: s.ki,
            freq_clamp_ppm: s.freq_clamp_ppm,
            max_freq_step_ppm: s.max_freq_step_ppm,
            step_threshold_s: s.step_threshold_s,
            lock_threshold_s: s.lock_threshold_s,
            lock_count: s.lock_count,
        },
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
    avg_data_rate_bps: Option<f64>,
    frame_rate_hz: Option<f64>,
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
        let (Some(ti), Some(li)) = (node_ix(nodes, &s.talker), node_ix(nodes, &s.listener)) else {
            w.push(format!("{ctx}: talker or listener is not a network node"));
            continue;
        };
        let t = talker_of(order[ti].part.as_ref());
        let bytes = match (s.bytes_per_frame, t.avg_data_rate_bps, t.frame_rate_hz) {
            (Some(b), _, _) => b,
            (None, Some(rate), Some(fps)) if fps > 0.0 => rate / fps / 8.0,
            _ => {
                w.push(format!(
                    "{ctx}: no bytesPerFrame and the talker has no avgDataRate/frameRate; stream not simulated"
                ));
                continue;
            }
        };
        let release = s
            .release
            .clone()
            .or_else(|| t.release.cloned())
            .unwrap_or_default();
        let pk = s
            .packetization
            .clone()
            .or_else(|| t.packetization.cloned())
            .unwrap_or_default();
        let mut release = release;
        if release.period_s.is_none() {
            if let Some(fps) = t.frame_rate_hz.filter(|f| *f > 0.0) {
                release.period_s = Some(1.0 / fps);
                w.push(
                    super::Draft {
                        path: format!("{ctx}.release.period"),
                        value: format!("{} s", 1.0 / fps),
                        note: "one frame per period at the talker's frame rate".into(),
                    }
                    .warning(),
                );
            }
        }
        let Some(traffic) = traffic(&release, &pk, bytes) else {
            w.push(format!("{ctx}: no release.period; stream not simulated"));
            continue;
        };
        out.push(StreamSpec {
            name: s.name.clone(),
            talker: ti,
            listener: li,
            criticality: s.criticality.as_str().into(),
            deadline_s: s.deadline_s,
            traffic,
            allocated_links: Vec::new(),
            broadcast: s.broadcast,
            group: s.group.clone().filter(|g| !g.is_empty()),
            group_mac: s.group_mac,
            udp_multicast_v4: s.udp_multicast_v4,
        });
    }
    out
}

/// The traffic of one stream with the elaborator's clamps; `None` without a positive period.
fn traffic(rel: &Release, pk: &Packetization, bytes: f64) -> Option<TrafficSpec> {
    let period_s = rel.period_s.filter(|p| *p > 0.0)?;
    Some(TrafficSpec {
        period_s,
        phase_s: rel.phase_s,
        active_fraction: rel.active_fraction.clamp(1e-6, 1.0),
        pattern: rel.pattern,
        lines_per_frame: rel.lines_per_frame.max(1),
        ip_version: pk.ip_version,
        mtu_b: pk.mtu_b,
        udp_payload_b: pk.udp_payload_b.max(1.0),
        vlan_tagged: pk.vlan_tagged,
        pcp: pk.pcp.min(7),
        dscp: pk.dscp.min(63),
        bytes_per_frame: bytes,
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
