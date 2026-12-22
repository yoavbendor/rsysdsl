//! [`NetSpec`] -> [`Network`]: the inverse of [`Network::to_spec`].
//!
//! `Network::from_spec(&spec)?.to_spec()` gives back `spec` for every spec the elaborator builds
//! (checked by `tests/net_import.rs`). Where the model holds a default and an override, the
//! import sets the value that makes lowering reproduce the spec: a port's PCP map is its own,
//! a stream's release, packetization and bytes per frame are its own, and the gPTP grandmaster
//! and the control loops are named. A spec value the model cannot express is an `Err` naming it,
//! never a silent approximation. Values the model keeps only for a run (`live`, `evidence`)
//! stay at their defaults.

use super::lower::covered_streams;
use super::*;
use crate::spec::{
    ClockSpec, HostSpec, LinkSpec, NetSpec, NodeKind, NodeSpec, PortSpec, RequirementSpec,
    StreamSpec, TrafficSpec,
};

/// A node of an imported spec: the part definition's name and its vocabulary part.
///
/// Lowering reads the name back as [`NetSpec::nodes`]`[i].type_name`, so a node that came from a
/// spec keeps that spec's part name.
#[derive(Debug, Clone)]
pub struct ImportedPart {
    pub type_name: String,
    pub device: ImportedDevice,
}

/// The vocabulary part of an [`ImportedPart`], one variant per [`DeviceRef`] kind.
#[derive(Debug, Clone)]
pub enum ImportedDevice {
    Bridge(Bridge),
    Sensor(Sensor),
    Ecu(Ecu),
    Actuator(Actuator),
    Station(EndStation),
}

impl NetNode for ImportedPart {
    fn type_name(&self) -> &str {
        &self.type_name
    }
    fn device(&self) -> DeviceRef<'_> {
        match &self.device {
            ImportedDevice::Bridge(b) => DeviceRef::Bridge(b),
            ImportedDevice::Sensor(s) => DeviceRef::Sensor(s),
            ImportedDevice::Ecu(e) => DeviceRef::Ecu(e),
            ImportedDevice::Actuator(a) => DeviceRef::Actuator(a),
            ImportedDevice::Station(st) => DeviceRef::Station(st),
        }
    }
    fn device_mut(&mut self) -> DeviceMut<'_> {
        match &mut self.device {
            ImportedDevice::Bridge(b) => DeviceMut::Bridge(b),
            ImportedDevice::Sensor(s) => DeviceMut::Sensor(s),
            ImportedDevice::Ecu(e) => DeviceMut::Ecu(e),
            ImportedDevice::Actuator(a) => DeviceMut::Actuator(a),
            ImportedDevice::Station(st) => DeviceMut::Station(st),
        }
    }
    fn clone_node(&self) -> Box<dyn NetNode> {
        Box::new(self.clone())
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

impl Network {
    /// Build the model of a resolved spec. The result lowers back to `spec`.
    ///
    /// Fails on a spec the model cannot hold exactly (see the module notes), naming the value.
    pub fn from_spec(spec: &NetSpec) -> Result<Network, String> {
        if !spec.code_defaults.is_empty() {
            return Err(format!(
                "{}: the spec has elaborator defaults ({}) that the model has no field for",
                spec.system,
                spec.code_defaults.join(", ")
            ));
        }
        check_order(spec)?;
        let mut net = Network::new(&spec.system);
        for n in &spec.nodes {
            let part = import_node(n)?;
            net.nodes.push(NodeEntry {
                name: n.name.clone(),
                part: Box::new(part),
            });
        }
        net.links = import_links(spec)?;
        net.streams = import_streams(spec)?;
        net.gptp = import_gptp(spec)?;
        net.sim = import_sim(spec);
        let (loops, requirements) = import_requirements(spec)?;
        net.loops = loops;
        net.requirements = requirements;
        Ok(net)
    }
}

/// Lowering sorts nodes and ports by name; a spec not in that order would be re-indexed.
fn check_order(spec: &NetSpec) -> Result<(), String> {
    if let Some(p) = spec.nodes.windows(2).find(|p| p[0].name >= p[1].name) {
        return Err(format!(
            "nodes `{}` and `{}` are not in name order (or repeated); lowering would re-index them",
            p[0].name, p[1].name
        ));
    }
    for n in &spec.nodes {
        if let Some(p) = n.ports.windows(2).find(|p| p[0].name > p[1].name) {
            return Err(format!(
                "{}: ports `{}` and `{}` are not in name order",
                n.name, p[0].name, p[1].name
            ));
        }
    }
    Ok(())
}

fn node_name(spec: &NetSpec, i: usize) -> Result<String, String> {
    spec.nodes
        .get(i)
        .map(|n| n.name.clone())
        .ok_or_else(|| format!("node index {i} is out of range"))
}

// ---------------------------------------------------------------------------------------------
// Nodes
// ---------------------------------------------------------------------------------------------

fn import_node(n: &NodeSpec) -> Result<ImportedPart, String> {
    if (n.kind == NodeKind::Bridge) != n.bridge.is_some() {
        return Err(format!(
            "{}: a bridge has a bridge part and only a bridge does",
            n.name
        ));
    }
    if n.kind != NodeKind::Sensor && (n.avg_data_rate_bps.is_some() || n.frame_rate_hz.is_some()) {
        return Err(format!(
            "{}: only a sensor has an average data rate and a frame rate",
            n.name
        ));
    }
    let device = match n.kind {
        NodeKind::Bridge => ImportedDevice::Bridge(import_bridge(n)?),
        NodeKind::Sensor => ImportedDevice::Sensor(Sensor {
            station: import_station(n)?,
            frame_rate_hz: n.frame_rate_hz,
            avg_data_rate_bps: n.avg_data_rate_bps,
            ..Sensor::default()
        }),
        NodeKind::Ecu => ImportedDevice::Ecu(Ecu {
            station: import_station(n)?,
            cores: n.cores,
        }),
        NodeKind::Actuator => ImportedDevice::Actuator(Actuator {
            station: import_station(n)?,
            ..Actuator::default()
        }),
        NodeKind::EndStation => ImportedDevice::Station(import_station(n)?),
    };
    Ok(ImportedPart {
        type_name: n.type_name.clone(),
        device,
    })
}

/// A bridge: its ports, its forwarding settings and its clock. Lowering gives a bridge no host
/// stack, no data rate and no NIC shaper, so a spec with one of those cannot come from a model.
fn import_bridge(n: &NodeSpec) -> Result<Bridge, String> {
    let zero_host = HostSpec {
        tx_processing: Dist::default(),
        rx_processing: Dist::default(),
        reassembly_timeout_s: 0.0,
        reassembly_buffer_b: 0.0,
    };
    if n.host != zero_host || n.egress_shaper.is_some() {
        return Err(format!(
            "{}: a bridge has no host stack or NIC shaper",
            n.name
        ));
    }
    let b = n
        .bridge
        .as_ref()
        .ok_or_else(|| format!("{}: no bridge part", n.name))?;
    let ports = n
        .ports
        .iter()
        .map(import_port)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Bridge {
        kind: b.kind,
        forwarding: if b.cut_through {
            ForwardingMode::CutThrough
        } else {
            ForwardingMode::StoreAndForward
        },
        fabric_latency: b.fabric_latency,
        shared_buffer_b: b.shared_buffer_b,
        multicast_entries: b.multicast_entries,
        unknown_multicast: if b.flood_unknown_multicast {
            UnknownMulticast::Flood
        } else {
            UnknownMulticast::Drop
        },
        loop_protection: b.loop_protection,
        allow: b.allow.clone(),
        clock: import_clock(&n.clock),
        grandmaster_capable: n.grandmaster_capable,
        ports,
        egress: Egress {
            shaper: parse_shaper(&b.shaper)?,
            pcp_to_queue: None,
            preemption_enabled: b.preemption,
            queue_capacity_b: queue_capacity(&n.ports)?,
        },
        parser_depth_b: b.parser_depth_b,
        tcam: b.tcam.clone(),
        tcam_only: b.tcam_only,
        l2: b.l2.clone(),
    })
}

/// An end station (a sensor, ECU, actuator or plain station): its one port, its NIC shaper,
/// its host stack and its clock.
fn import_station(n: &NodeSpec) -> Result<EndStation, String> {
    let [port] = n.ports.as_slice() else {
        return Err(format!(
            "{}: an end station has one port, the spec has {}",
            n.name,
            n.ports.len()
        ));
    };
    Ok(EndStation {
        clock: import_clock(&n.clock),
        grandmaster_capable: n.grandmaster_capable,
        nic: import_nic(n)?,
        stack: HostStack {
            tx_processing: n.host.tx_processing,
            rx_processing: n.host.rx_processing,
            reassembly_timeout_s: n.host.reassembly_timeout_s,
            reassembly_buffer_b: n.host.reassembly_buffer_b,
        },
        eth: import_port(port)?,
        egress: Egress {
            queue_capacity_b: queue_capacity(&n.ports)?,
            ..Egress::default()
        },
    })
}

/// The NIC's token bucket. Lowering turns a shaper that is not positive off, so one cannot come
/// from a model.
fn import_nic(n: &NodeSpec) -> Result<Nic, String> {
    let mut nic = Nic::default();
    if let Some(v) = n.nic {
        nic.tx_queues = v.tx_queues;
        nic.interrupt_coalescing_s = v.interrupt_coalescing_s;
        nic.hw_timestamping = v.hw_timestamping;
    }
    if let Some(s) = n.egress_shaper {
        if !(s.rate_bps > 0.0 && s.burst_b > 0.0) {
            return Err(format!(
                "{}: a NIC shaper must have a positive rate and burst",
                n.name
            ));
        }
        nic.shaping_rate_bps = Some(s.rate_bps);
        nic.shaping_burst_b = s.burst_b;
    }
    Ok(nic)
}

// ---------------------------------------------------------------------------------------------
// Ports, clocks, egress
// ---------------------------------------------------------------------------------------------

/// A port. Its PCP map is its own (the node's egress stays empty, so lowering uses this map).
fn import_port(p: &PortSpec) -> Result<EthPort, String> {
    if p.vlans.is_empty() || p.vlans.iter().any(|v| !(1..=4094).contains(v)) {
        return Err(format!(
            "port `{}`: its VLANs must be one or more IDs in 1..4094",
            p.name
        ));
    }
    Ok(EthPort {
        name: p.name.clone(),
        link_speed_bps: p.link_speed_bps,
        phy_tx_latency_s: p.phy_tx_latency_s,
        phy_rx_latency_s: p.phy_rx_latency_s,
        gptp_vlan: p.gptp_vlan,
        frame_size_limits: p.frame_size_limits,
        mac: p.mac,
        ip: p.ip,
        prefix_len: p.prefix_len,
        vlans: p.vlans.clone(),
        native_vlan: p.vlans[0],
        pcp_to_queue: Some(p.pcp_to_queue),
        allow: p.allow.clone(),
        live: PortLive::default(),
    })
}

/// The one queue capacity of a node's egress. Lowering gives every queue of every port of a node
/// the same capacity, so the ports must agree and each must be uniform over its queues.
fn queue_capacity(ports: &[PortSpec]) -> Result<Option<f64>, String> {
    let mut common: Option<Option<f64>> = None;
    for p in ports {
        let first = p.queue_capacity_b[0];
        if p.queue_capacity_b.iter().any(|c| *c != first) {
            return Err(format!(
                "port `{}`: queue capacities differ between queues; the model has one per node",
                p.name
            ));
        }
        match common {
            None => common = Some(first),
            Some(c) if c != first => {
                return Err(format!(
                    "port `{}`: queue capacity differs from the node's other ports; the model has one per node",
                    p.name
                ))
            }
            Some(_) => {}
        }
    }
    Ok(common.flatten())
}

fn import_clock(c: &ClockSpec) -> PtpClock {
    PtpClock {
        nominal_drift_ppm: c.drift_bound_ppm,
        drift_wander_ppm_per_s: c.drift_wander_ppm_per_s,
        initial_offset_s: c.initial_offset_bound_s,
        drift_ppm: c.drift_ppm,
        start_offset_s: c.initial_offset_s,
        timestamp_resolution_s: c.timestamp_resolution_s,
        timestamp_point: c.timestamp_point,
        timestamp_jitter: c.timestamp_jitter,
        servo: ClockServo {
            kp: c.servo.kp,
            ki: c.servo.ki,
            freq_clamp_ppm: c.servo.freq_clamp_ppm,
            max_freq_step_ppm: c.servo.max_freq_step_ppm,
            step_threshold_s: c.servo.step_threshold_s,
            lock_threshold_s: c.servo.lock_threshold_s,
            lock_count: c.servo.lock_count,
        },
        live: ClockLive::default(),
    }
}

fn parse_shaper(s: &str) -> Result<ShaperKind, String> {
    [
        ShaperKind::StrictPriority,
        ShaperKind::CreditBased,
        ShaperKind::TimeAware,
        ShaperKind::Asynchronous,
    ]
    .into_iter()
    .find(|k| k.as_str() == s)
    .ok_or_else(|| format!("`{s}` is not a shaper kind"))
}

// ---------------------------------------------------------------------------------------------
// Links
// ---------------------------------------------------------------------------------------------

fn import_links(spec: &NetSpec) -> Result<Vec<Link>, String> {
    spec.links.iter().map(|l| import_link(l, spec)).collect()
}

/// A link. Its speed is not a field of its own: lowering takes the slower port, so the spec's
/// speed must be that.
fn import_link(l: &LinkSpec, spec: &NetSpec) -> Result<Link, String> {
    if l.name.is_empty() {
        return Err("a link has no name; lowering would name it from its ends".into());
    }
    let (a, a_speed) = link_end(l, l.a, spec)?;
    let (b, b_speed) = link_end(l, l.b, spec)?;
    if l.speed_bps != a_speed.min(b_speed) {
        return Err(format!(
            "link `{}`: speed {} bit/s is not the slower port's; the model derives it",
            l.name, l.speed_bps
        ));
    }
    Ok(Link {
        name: l.name.clone(),
        a,
        b,
        propagation_delay_s: l.propagation_delay_s,
        delay_asymmetry_s: l.delay_asymmetry_s,
        bit_error_rate: l.bit_error_rate,
        allow: l.allow.clone(),
    })
}

/// One end of a link as (node name, port name), and the port's speed.
fn link_end(
    l: &LinkSpec,
    (n, p): (usize, usize),
    spec: &NetSpec,
) -> Result<((String, String), f64), String> {
    let node = spec
        .nodes
        .get(n)
        .ok_or_else(|| format!("link `{}`: node index {n} is out of range", l.name))?;
    let port = node.ports.get(p).ok_or_else(|| {
        format!(
            "link `{}`: port index {p} of `{}` is out of range",
            l.name, node.name
        )
    })?;
    Ok(((node.name.clone(), port.name.clone()), port.link_speed_bps))
}

// ---------------------------------------------------------------------------------------------
// Streams
// ---------------------------------------------------------------------------------------------

fn import_streams(spec: &NetSpec) -> Result<Vec<Stream>, String> {
    spec.streams
        .iter()
        .map(|s| import_stream(s, spec))
        .collect()
}

/// A stream. Its release, packetization and bytes per frame are its own (the talker's are not
/// consulted), and its allocation is the link names in order.
fn import_stream(s: &StreamSpec, spec: &NetSpec) -> Result<Stream, String> {
    let allocated = s
        .allocated_links
        .iter()
        .map(|&i| {
            spec.links
                .get(i)
                .map(|l| l.name.clone())
                .ok_or_else(|| format!("stream `{}`: link index {i} is out of range", s.name))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if s.group.as_deref() == Some("") {
        return Err(format!(
            "stream `{}`: an empty multicast group is no group",
            s.name
        ));
    }
    Ok(Stream {
        name: s.name.clone(),
        talker: node_name(spec, s.talker)?,
        listener: node_name(spec, s.listener)?,
        criticality: parse_criticality(&s.criticality)?,
        deadline_s: s.deadline_s,
        release: Some(import_release(&s.traffic)),
        packetization: Some(import_packetization(&s.traffic)),
        bytes_per_frame: Some(s.traffic.bytes_per_frame),
        group: s.group.clone(),
        group_mac: s.group_mac,
        udp_multicast_v4: s.udp_multicast_v4,
        broadcast: s.broadcast,
        allocated,
        live: StreamLive::default(),
    })
}

fn import_release(t: &TrafficSpec) -> Release {
    Release {
        period_s: Some(t.period_s),
        phase_s: t.phase_s,
        active_fraction: t.active_fraction,
        pattern: t.pattern,
        lines_per_frame: t.lines_per_frame,
    }
}

fn import_packetization(t: &TrafficSpec) -> Packetization {
    Packetization {
        ip_version: t.ip_version,
        mtu_b: t.mtu_b,
        udp_payload_b: t.udp_payload_b,
        vlan_tagged: t.vlan_tagged,
        pcp: t.pcp,
        dscp: t.dscp,
    }
}

fn parse_criticality(s: &str) -> Result<Criticality, String> {
    [
        Criticality::Sync,
        Criticality::Safety,
        Criticality::Control,
        Criticality::Sensing,
        Criticality::Management,
        Criticality::BestEffort,
    ]
    .into_iter()
    .find(|c| c.as_str() == s)
    .ok_or_else(|| format!("`{s}` is not a criticality"))
}

// ---------------------------------------------------------------------------------------------
// gPTP, simulation settings
// ---------------------------------------------------------------------------------------------

/// The gPTP domain. The grandmaster is named, so lowering reports no draft for it. With none
/// named, lowering picks the first capable node, so a spec with no grandmaster and a capable
/// node cannot come from a model.
fn import_gptp(spec: &NetSpec) -> Result<GptpDomain, String> {
    let g = &spec.gptp;
    let grandmaster = match g.grandmaster {
        Some(i) => Some(node_name(spec, i)?),
        None if spec.nodes.iter().any(|n| n.grandmaster_capable) => {
            return Err(format!(
                "{}: no grandmaster, yet a node is grandmaster capable",
                g.name
            ))
        }
        None => None,
    };
    Ok(GptpDomain {
        name: g.name.clone(),
        profile: GptpProfile {
            domain_number: g.domain_number,
            log_sync_interval: g.log_sync_interval,
            log_pdelay_req_interval: g.log_pdelay_req_interval,
            sync_receipt_timeout: g.sync_receipt_timeout,
            allowed_lost_responses: g.allowed_lost_responses,
            neighbor_prop_delay_thresh_s: g.neighbor_prop_delay_thresh_s,
            bmca_enabled: g.bmca_enabled,
            two_step: g.two_step,
            as_capable_static: g.as_capable_static,
            neighbor_rate_ratio_window: g.nrr_window,
            ptp_pcp: g.ptp_pcp,
            ..GptpProfile::default()
        },
        grandmaster,
        sync_links: g.sync_links.clone(),
        ptp_epoch_s: g.ptp_epoch_s,
        current_utc_offset_s: g.utc_offset_s,
    })
}

fn import_sim(spec: &NetSpec) -> SimulationConfig {
    let s = &spec.sim;
    SimulationConfig {
        duration_s: s.duration_s,
        warmup_s: s.warmup_s,
        seed: s.seed,
        trace_level: s.trace_level,
        trace_sample_interval_s: s.trace_sample_interval_s,
    }
}

// ---------------------------------------------------------------------------------------------
// Requirements and control loops
// ---------------------------------------------------------------------------------------------

/// The requirements, and the control loops of the spec. A `StreamDeadline` names its satisfying
/// element (`by`); lowering derives its covered streams from that name, so the import checks
/// that the covered set is the spec's, and fails otherwise.
fn import_requirements(spec: &NetSpec) -> Result<(Vec<ControlLoop>, Vec<Requirement>), String> {
    // Lowering reads only a loop's name, controller, inputs and outputs; the rest of the
    // ControlLoop fields (sample period, execution model, ...) are not in the spec and stay default.
    let loops: Vec<ControlLoop> = spec
        .control_loops
        .iter()
        .map(|l| ControlLoop {
            name: l.name.clone(),
            controller: l.controller.clone(),
            inputs: l.inputs.clone(),
            outputs: l.outputs.clone(),
            sample_period_s: l.sample_period_s,
            execution_model: match l.execution_model.as_str() {
                "timeTriggered" => ExecutionModel::TimeTriggered,
                "logicalExecutionTime" => ExecutionModel::LogicalExecutionTime,
                _ => ExecutionModel::EventTriggered,
            },
            delay_compensation: l.delay_compensation,
            max_input_age_s: l.max_input_age_s,
        })
        .collect();
    let mut reqs = Vec::new();
    for r in &spec.requirements {
        match r {
            RequirementSpec::SyncAccuracy {
                id,
                max_offset_s,
                settle_time_s,
            } => reqs.push(Requirement {
                id: id.clone(),
                by: spec.gptp.name.clone(),
                kind: RequirementKind::SyncAccuracy {
                    max_offset_s: *max_offset_s,
                    settle_time_s: *settle_time_s,
                },
                evidence: None,
            }),
            RequirementSpec::StreamDeadline {
                id,
                max_loss_ratio,
                streams,
                by,
            } => {
                check_covers(id, by, streams, &loops, spec)?;
                reqs.push(Requirement {
                    id: id.clone(),
                    by: by.clone(),
                    kind: RequirementKind::StreamDeadline {
                        max_loss_ratio: *max_loss_ratio,
                    },
                    evidence: None,
                });
            }
        }
    }
    Ok((loops, reqs))
}

/// Fails when `by` (with the spec's loops) does not cover exactly the spec's streams. A `by`
/// that names neither a loop nor a stream covers nothing, so it is named in the error.
fn check_covers(
    id: &str,
    by: &str,
    want: &[usize],
    loops: &[ControlLoop],
    spec: &NetSpec,
) -> Result<(), String> {
    if let Some(&bad) = want.iter().find(|&&i| i >= spec.streams.len()) {
        return Err(format!(
            "requirement `{id}`: stream index {bad} is out of range"
        ));
    }
    let named = loops.iter().any(|l| l.name == by) || spec.streams.iter().any(|s| s.name == by);
    if !want.is_empty() && !named {
        return Err(format!(
            "requirement `{id}`: `by {by}` names neither a control loop nor a stream"
        ));
    }
    if covered_streams(by, loops, &spec.streams, &spec.nodes) != want {
        return Err(format!(
            "requirement `{id}`: `by {by}` does not cover exactly the spec's streams"
        ));
    }
    Ok(())
}

/// What [`through_model`] did with a spec.
#[derive(Debug, Clone, PartialEq)]
pub enum Route {
    /// The spec was imported into a model, and the run uses what the model lowers to.
    Model,
    /// The model cannot hold the spec (the reason); the run uses the spec as it is.
    SpecOnly(String),
}

/// Import `spec` into a Rust model and lower it again, so every run goes through the model.
/// The elaborator's warnings (such as `lift:` notes, which lowering does not produce) are
/// kept. When the model cannot hold the spec, the spec is returned unchanged with the reason.
pub fn through_model(spec: NetSpec) -> (NetSpec, Route) {
    let net = match Network::from_spec(&spec) {
        Ok(n) => n,
        Err(e) => return (spec, Route::SpecOnly(e)),
    };
    match net.to_spec() {
        Ok(mut lowered) => {
            lowered.warnings.clone_from(&spec.warnings);
            lowered.code_defaults.clone_from(&spec.code_defaults);
            lowered.findings.clone_from(&spec.findings);
            if lowered != spec {
                return (
                    spec,
                    Route::SpecOnly("the imported model lowers to a different spec".into()),
                );
            }
            (lowered, Route::Model)
        }
        Err(e) => (spec, Route::SpecOnly(e)),
    }
}
