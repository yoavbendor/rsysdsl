//! Emit OMG-valid SysML v2 text referencing the `SysmlStdNet` vocabulary for any `NetSpec`.

use crate::net_spec::{
    BridgeKind, NetSpec, NodeKind, NodeSpec, PortSpec, RequirementSpec, StreamSpec, TxPattern,
};

pub fn emit_net_sysml(spec: &NetSpec) -> String {
    let mut out = String::new();
    out.push_str(&format!("package {}Pkg {{\n", spec.system));
    out.push_str("  private import ScalarValues::*;\n");
    out.push_str("  private import ISQ::*;\n");
    out.push_str("  private import SI::*;\n");
    out.push_str("  private import SysmlStdNet::*;\n\n");
    out.push_str(&format!("  part {} {{\n", spec.system));
    out.push_str(&format!(
        "    part sim : SimulationConfig {{ :>> duration = {:.6} [s]; :>> warmup = {:.6} [s]; :>> seed = {}; }}\n",
        spec.duration_s, spec.warmup_s, spec.seed
    ));
    out.push_str(&format!(
        "    part {} : GptpDomain {{\n      attribute :>> profile {{ :>> domainNumber = {}; :>> logSyncInterval = {}; }}\n",
        spec.gptp.name, spec.gptp.domain_number, spec.gptp.log_sync_interval
    ));
    if let Some(gm) = &spec.gptp.grandmaster {
        out.push_str(&format!("      ref :>> grandmaster = {gm}.clock;\n"));
    }
    out.push_str("    }\n\n");

    for n in &spec.nodes {
        emit_node(&mut out, n);
    }
    out.push('\n');
    for l in &spec.links {
        out.push_str(&format!(
            "    interface {} : EthLink connect {}.{} to {}.{} {{ attribute :>> propagationDelay = {:.9} [s]; }}\n",
            l.name, l.a_node, l.a_port, l.b_node, l.b_port, l.delay_ab_s
        ));
    }
    out.push('\n');
    for s in &spec.streams {
        emit_stream(&mut out, s);
    }
    out.push('\n');
    for r in &spec.requirements {
        emit_satisfy(&mut out, r, &spec.gptp.name);
    }
    out.push_str("  }\n\n");
    for r in &spec.requirements {
        emit_requirement_def(&mut out, r);
    }
    out.push_str("}\n");
    out
}

fn emit_node(out: &mut String, n: &NodeSpec) {
    let base = match n.kind {
        NodeKind::Sensor => "NetworkedSensor",
        NodeKind::Ecu => "ControlEcu",
        NodeKind::Mcu => "Mcu",
        NodeKind::Actuator => "Actuator",
        NodeKind::EndStation => "EndStation",
        NodeKind::Bridge => "Bridge",
    };
    out.push_str(&format!("    part {} : {base} {{\n", n.name));
    if n.grandmaster_capable {
        out.push_str("      :>> isGrandmasterCapable = true;\n");
    }
    if let Some(drift) = n.clock.drift_ppm {
        out.push_str(&format!(
            "      part :>> clock {{ :>> nominalDriftPpm = {drift:.3}; }}\n"
        ));
    }
    if let Some(b) = &n.bridge {
        let kind = match b.kind {
            BridgeKind::TimeAware => "timeAware",
            BridgeKind::Transparent => "transparent",
        };
        out.push_str(&format!("      :>> kind = BridgeKind::{kind};\n"));
        if let Some(sb) = b.shared_buffer_b {
            out.push_str(&format!("      :>> sharedBuffer = {sb:.0} [B];\n"));
        }
        if b.management_capacity_mps.is_some() || b.management.is_some() {
            out.push_str("      part management : SwitchManagement {}\n");
        }
    }
    let is_bridge = n.bridge.is_some();
    for p in &n.ports {
        emit_port(out, p, is_bridge);
    }
    out.push_str("    }\n");
}

fn emit_port(out: &mut String, p: &PortSpec, is_bridge: bool) {
    let head = if is_bridge {
        format!("port {} :> ports", p.name)
    } else if p.name == "eth" {
        "port :>> eth".to_string()
    } else {
        format!("port {} :> otherPorts", p.name)
    };
    let mut attrs = format!(":>> linkSpeed = {:.0} [bit/s];", p.link_speed_bps);
    if !p.vlans.is_empty() {
        attrs.push_str(&format!(" :>> nativeVlan = {};", p.native_vlan));
        let val = if p.vlans.len() == 1 {
            p.vlans[0].to_string()
        } else {
            let list = p
                .vlans
                .iter()
                .map(u16::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            format!("({list})")
        };
        attrs.push_str(&format!(" :>> vlans = {val};"));
    }
    out.push_str(&format!("      {head} {{ {attrs} }}\n"));
}

fn emit_stream(out: &mut String, s: &StreamSpec) {
    let pat = match s.pattern {
        TxPattern::Paced => "paced",
        TxPattern::PerLineBurst => "perLineBurst",
        TxPattern::SingleBurst => "singleBurst",
    };
    out.push_str(&format!(
        "    #stream flow {} of UdpDatagram from {}.{} to {}.{} {{\n",
        s.name, s.from_node, s.from_port, s.to_node, s.to_port
    ));
    out.push_str(&format!(
        "      :>> bytesPerFrame = {:.0} [B];\n",
        s.bytes_per_frame
    ));
    if let Some(dl) = s.deadline_s {
        out.push_str(&format!("      :>> deadline = {dl:.6} [s];\n"));
    }
    out.push_str(&format!(
        "      attribute :>> release {{ :>> period = {:.6} [s]; :>> phase = {:.6} [s]; :>> pattern = TxPattern::{pat}; }}\n",
        s.period_s, s.phase_s
    ));
    out.push_str(&format!(
        "      attribute :>> packetization {{ :>> vid = {}; :>> pcp = {}; :>> udpPayloadPerDatagram = {:.0} [B]; }}\n    }}\n",
        s.vlan, s.pcp, s.udp_payload_b
    ));
}

fn emit_satisfy(out: &mut String, r: &RequirementSpec, gptp_name: &str) {
    match r {
        RequirementSpec::SyncAccuracy { id, .. } => {
            out.push_str(&format!("    satisfy {id} by {gptp_name};\n"));
        }
        RequirementSpec::StreamDeadline { id, stream, .. } => {
            out.push_str(&format!("    satisfy {id} by {stream};\n"));
        }
        RequirementSpec::DomainSyncAccuracy { id, domain, .. } => {
            out.push_str(&format!("    satisfy {id} by {domain};\n"));
        }
        RequirementSpec::CrossDomainAccuracy { .. } | RequirementSpec::PipelineDeadline { .. } => {}
    }
}

fn emit_requirement_def(out: &mut String, r: &RequirementSpec) {
    match r {
        RequirementSpec::SyncAccuracy {
            id,
            max_offset_s,
            settle_time_s,
        }
        | RequirementSpec::DomainSyncAccuracy {
            id,
            max_offset_s,
            settle_time_s,
            ..
        } => {
            out.push_str(&format!(
                "  requirement {id} : SyncAccuracy {{ :>> maxOffset = {max_offset_s:.9} [s]; :>> settleTime = {settle_time_s:.6} [s]; }}\n"
            ));
        }
        RequirementSpec::StreamDeadline {
            id, max_loss_ratio, ..
        } => {
            out.push_str(&format!(
                "  requirement {id} : StreamDeadline {{ :>> maxLossRatio = {max_loss_ratio:.6}; }}\n"
            ));
        }
        RequirementSpec::CrossDomainAccuracy { .. } | RequirementSpec::PipelineDeadline { .. } => {}
    }
}
