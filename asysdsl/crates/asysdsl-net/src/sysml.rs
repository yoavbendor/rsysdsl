//! Emit OMG-valid SysML v2 text referencing the `SysmlStdNet` vocabulary for any `NetSpec`.

use crate::spec::{BridgeKind, NetSpec, NodeKind, RequirementSpec};

pub fn emit_net_sysml(spec: &NetSpec) -> String {
    let mut out = String::new();
    out.push_str(&format!("package {} {{\n", spec.system));
    out.push_str("  private import ScalarValues::*;\n");
    out.push_str("  private import SI::*;\n");
    out.push_str("  private import SysmlStdNet::*;\n\n");
    out.push_str(&format!(
        "  part def {}System :> NetworkSystem {{\n",
        spec.system
    ));
    out.push_str(&format!(
        "    attribute :>> simDuration = {:.6} [s];\n",
        spec.duration_s
    ));
    out.push_str(&format!("    attribute :>> seed = {};\n\n", spec.seed));

    out.push_str(&format!("    part {} : GptpDomain {{\n", spec.gptp.name));
    if let Some(gm) = &spec.gptp.grandmaster {
        out.push_str(&format!("      ref :>> grandmaster = {gm}.clock;\n"));
    }
    out.push_str(&format!(
        "      attribute :>> logSyncInterval = {};\n    }}\n\n",
        spec.gptp.log_sync_interval
    ));

    for n in &spec.nodes {
        let base = match n.kind {
            NodeKind::Sensor => "Sensor",
            NodeKind::Ecu => "Ecu",
            NodeKind::Mcu => "Mcu",
            NodeKind::Actuator => "Actuator",
            NodeKind::EndStation => "EndStation",
            NodeKind::Bridge => "Bridge",
        };
        out.push_str(&format!("    part {} : {base} {{\n", n.name));
        if let Some(b) = &n.bridge {
            let kind = match b.kind {
                BridgeKind::TimeAware => "timeAware",
                BridgeKind::Transparent => "transparent",
            };
            out.push_str(&format!("      attribute :>> kind = BridgeKind::{kind};\n"));
            if let Some(sb) = b.shared_buffer_b {
                out.push_str(&format!(
                    "      attribute :>> sharedBuffer = {sb:.0} [B];\n"
                ));
            }
        }
        for p in &n.ports {
            out.push_str(&format!(
                "      port {} : EthPort {{ attribute :>> linkSpeed = {:.0} [bit/s]; }}\n",
                p.name, p.link_speed_bps
            ));
        }
        out.push_str("    }\n");
    }

    out.push('\n');
    for l in &spec.links {
        out.push_str(&format!(
            "    connection {} : EthernetLink connect {}.{} to {}.{};\n",
            l.name, l.a_node, l.a_port, l.b_node, l.b_port
        ));
    }

    out.push('\n');
    for s in &spec.streams {
        out.push_str(&format!(
            "    flow {} : UdpStream {{ attribute :>> vlanId = {}; attribute :>> pcp = {}; attribute :>> bytesPerFrame = {:.0} [B]; attribute :>> period = {:.6} [s]; }}\n",
            s.name, s.vlan, s.pcp, s.bytes_per_frame, s.period_s
        ));
    }

    out.push('\n');
    for r in &spec.requirements {
        match r {
            RequirementSpec::SyncAccuracy {
                id,
                max_offset_s,
                settle_time_s,
            } => {
                out.push_str(&format!(
                    "    satisfy requirement {id} : SyncAccuracy {{ attribute :>> maxOffset = {:.9} [s]; attribute :>> settleTime = {:.6} [s]; }} by {};\n",
                    max_offset_s, settle_time_s, spec.gptp.name
                ));
            }
            RequirementSpec::StreamDeadline {
                id,
                stream,
                max_loss_ratio,
            } => {
                out.push_str(&format!(
                    "    satisfy requirement {id} : StreamDeadline {{ attribute :>> maxLossRatio = {:.6}; }} by {stream};\n",
                    max_loss_ratio
                ));
            }
            RequirementSpec::DomainSyncAccuracy {
                id,
                domain,
                max_offset_s,
                settle_time_s,
            } => {
                out.push_str(&format!(
                    "    satisfy requirement {id} : SyncAccuracy {{ attribute :>> maxOffset = {:.9} [s]; attribute :>> settleTime = {:.6} [s]; }} by {domain};\n",
                    max_offset_s, settle_time_s
                ));
            }
            RequirementSpec::CrossDomainAccuracy {
                id,
                node,
                max_error_s,
                settle_time_s,
                ..
            } => {
                out.push_str(&format!(
                    "    satisfy requirement {id} : CrossDomainAccuracy {{ attribute :>> maxError = {:.9} [s]; attribute :>> settleTime = {:.6} [s]; }} by {node};\n",
                    max_error_s, settle_time_s
                ));
            }
            RequirementSpec::PipelineDeadline {
                id,
                pipeline,
                max_overrun_drops,
            } => {
                out.push_str(&format!(
                    "    satisfy requirement {id} : PipelineDeadline {{ attribute :>> maxOverrunDrops = {max_overrun_drops}; }} by {pipeline};\n"
                ));
            }
        }
    }

    out.push_str("  }\n}\n");
    out
}
