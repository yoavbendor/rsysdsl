//! Loader for parent `rsysdsl` `sysml-net` `spec.json` files (e.g. `golden/network/spec.json`).
//!
//! Converts `sysml-net`'s resolved JSON schema directly into `asysdsl_net::NetSpec` without
//! depending on `crates/sysml-net` or `rnanoarrow`.

use serde_json::Value;
use sysml_micro::net_spec::{
    Allow, BridgeKind, BridgeSpec, ClockSpec, ForwardingMode, GptpDomainSpec, IpVersion, LinkSpec,
    LoopProtection, ManagementCpuSpec, NetSpec, NodeKind, NodeSpec, PortSpec, RequirementSpec,
    ServoSettings, ShaperSpec, StaticGroupEntry, StreamSpec, TcamAction, TcamRule, TimestampPoint,
    TraceLevel, TxPattern, UnknownMulticast,
};

/// Parse a parent `sysml-net` `spec.json` document into an `asysdsl_net::NetSpec`.
pub fn load_sysml_net_spec_json(text: &str) -> Result<NetSpec, String> {
    let root: Value = serde_json::from_str(text).map_err(|e| format!("invalid JSON: {e}"))?;
    let system = root["system"].as_str().unwrap_or("Network").to_string();
    let mut spec = NetSpec::new(system);

    if let Some(sim) = root.get("sim") {
        spec.duration_s = sim["duration_s"].as_f64().unwrap_or(1.0);
        spec.warmup_s = sim["warmup_s"].as_f64().unwrap_or(0.0);
        spec.seed = sim["seed"].as_u64().unwrap_or(1);
        spec.trace_level = match sim["trace_level"].as_str().unwrap_or("events") {
            "summary" => TraceLevel::Summary,
            "full" => TraceLevel::Full,
            _ => TraceLevel::Events,
        };
    }

    // 1) Nodes
    let empty_arr = Vec::new();
    let nodes_json = root["nodes"].as_array().unwrap_or(&empty_arr);
    for nj in nodes_json {
        spec.nodes.push(parse_node(nj));
    }

    // 2) gPTP domain (grandmaster is a node index in sysml-net spec.json)
    if let Some(g) = root.get("gptp") {
        spec.gptp = parse_gptp(g, &spec.nodes);
    }
    if let Some(doms) = root.get("gptp_domains").and_then(|v| v.as_array()) {
        for d in doms {
            spec.gptp_domains.push(parse_gptp(d, &spec.nodes));
        }
    }

    // 3) Links (`a: [node_idx, port_idx]`, `b: [node_idx, port_idx]`)
    for lj in root["links"].as_array().unwrap_or(&empty_arr) {
        let a_ni = lj["a"][0].as_u64().unwrap_or(0) as usize;
        let a_pi = lj["a"][1].as_u64().unwrap_or(0) as usize;
        let b_ni = lj["b"][0].as_u64().unwrap_or(0) as usize;
        let b_pi = lj["b"][1].as_u64().unwrap_or(0) as usize;
        let (Some(an), Some(bn)) = (spec.nodes.get(a_ni), spec.nodes.get(b_ni)) else {
            continue;
        };
        let a_port = an
            .ports
            .get(a_pi)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "p0".into());
        let b_port = bn
            .ports
            .get(b_pi)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "p0".into());
        let prop = lj["propagation_delay_s"].as_f64().unwrap_or(25e-9);
        let asym = lj["delay_asymmetry_s"].as_f64().unwrap_or(0.0);
        let cable = lj.get("cable");
        spec.links.push(LinkSpec {
            name: lj["name"].as_str().unwrap_or("link").into(),
            a_node: an.name.clone(),
            a_port,
            b_node: bn.name.clone(),
            b_port,
            delay_ab_s: (prop + asym).max(0.0),
            delay_ba_s: (prop - asym).max(0.0),
            bit_error_rate: lj["bit_error_rate"].as_f64().unwrap_or(0.0),
            connected_at_s: cable
                .and_then(|c| c["connected_at_s"].as_f64())
                .unwrap_or(0.0),
            disconnected_at_s: cable.and_then(|c| c["disconnected_at_s"].as_f64()),
            reconnected_at_s: cable.and_then(|c| c["reconnected_at_s"].as_f64()),
            link_up_time_s: cable
                .and_then(|c| c["link_up_time_s"].as_f64())
                .unwrap_or(0.0),
            allow: parse_allows(lj.get("allow")),
        });
    }

    // 4) Streams (`talker: node_idx`, `listener: node_idx`)
    for sj in root["streams"].as_array().unwrap_or(&empty_arr) {
        let ti = sj["talker"].as_u64().unwrap_or(0) as usize;
        let li = sj["listener"].as_u64().unwrap_or(0) as usize;
        let (Some(tn), Some(ln)) = (spec.nodes.get(ti), spec.nodes.get(li)) else {
            continue;
        };
        let from_port = tn
            .ports
            .first()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "eth".into());
        let to_port = ln
            .ports
            .first()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "eth".into());
        let tr = &sj["traffic"];
        spec.streams.push(StreamSpec {
            name: sj["name"].as_str().unwrap_or("stream").into(),
            from_node: tn.name.clone(),
            from_port,
            to_node: ln.name.clone(),
            to_port,
            vlan: sj["vlan"].as_u64().unwrap_or(1) as u16,
            pcp: tr["pcp"].as_u64().unwrap_or(0) as u8,
            bytes_per_frame: tr["bytes_per_frame"].as_f64().unwrap_or(1400.0),
            udp_payload_b: tr["udp_payload_b"].as_f64().unwrap_or(1400.0),
            period_s: tr["period_s"].as_f64().unwrap_or(0.01),
            phase_s: tr["phase_s"].as_f64().unwrap_or(0.0),
            pattern: match tr["pattern"].as_str().unwrap_or("paced") {
                "perLineBurst" => TxPattern::PerLineBurst,
                "singleBurst" => TxPattern::SingleBurst,
                _ => TxPattern::Paced,
            },
            active_fraction: tr["active_fraction"].as_f64().unwrap_or(1.0),
            lines_per_frame: tr["lines_per_frame"].as_u64().unwrap_or(16) as u32,
            ip: match tr["ip_version"].as_str().unwrap_or("ipv4") {
                "ipv6" => IpVersion::Ipv6,
                _ => IpVersion::Ipv4,
            },
            mtu: tr["mtu_b"].as_f64().unwrap_or(1500.0) as u32,
            deadline_s: sj["deadline_s"].as_f64(),
            group: sj["group"].as_str().map(String::from),
            broadcast: sj["broadcast"].as_bool().unwrap_or(false),
            allow: parse_allows(sj.get("allow")),
        });
    }

    // 5) Requirements
    for rj in root["requirements"].as_array().unwrap_or(&empty_arr) {
        let id = rj["id"].as_str().unwrap_or("Req").to_string();
        match rj["kind"].as_str().unwrap_or("") {
            "syncAccuracy" => spec.requirements.push(RequirementSpec::SyncAccuracy {
                id,
                max_offset_s: rj["max_offset_s"].as_f64().unwrap_or(1e-6),
                settle_time_s: rj["settle_time_s"].as_f64().unwrap_or(0.5),
            }),
            "streamDeadline" => {
                let max_loss = rj["max_loss_ratio"].as_f64().unwrap_or(0.0);
                if let Some(indices) = rj["streams"].as_array() {
                    for (k, sv) in indices.iter().enumerate() {
                        if let Some(si) = sv.as_u64().map(|u| u as usize) {
                            if let Some(st) = spec.streams.get(si) {
                                let rid = if indices.len() == 1 {
                                    id.clone()
                                } else {
                                    format!("{id}_{k}")
                                };
                                spec.requirements.push(RequirementSpec::StreamDeadline {
                                    id: rid,
                                    stream: st.name.clone(),
                                    max_loss_ratio: max_loss,
                                });
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    Ok(spec)
}

fn parse_node(nj: &Value) -> NodeSpec {
    let kind = match nj["kind"].as_str().unwrap_or("endStation") {
        "sensor" => NodeKind::Sensor,
        "ecu" => NodeKind::Ecu,
        "mcu" => NodeKind::Mcu,
        "actuator" => NodeKind::Actuator,
        "bridge" => NodeKind::Bridge,
        _ => NodeKind::EndStation,
    };
    let ports: Vec<PortSpec> = nj["ports"]
        .as_array()
        .map(|arr| arr.iter().map(parse_port).collect())
        .unwrap_or_default();
    let mut node = if kind == NodeKind::Bridge {
        NodeSpec::bridge(
            nj["name"].as_str().unwrap_or("sw"),
            ports,
            parse_bridge(&nj["bridge"]),
        )
    } else {
        NodeSpec::end_station(nj["name"].as_str().unwrap_or("node"), kind, ports)
    };
    if let Some(c) = nj.get("clock") {
        node.clock = ClockSpec {
            nominal_drift_ppm: c["drift_bound_ppm"].as_f64().unwrap_or(50.0),
            initial_offset_s: c["initial_offset_bound_s"].as_f64().unwrap_or(10e-6),
            drift_ppm: c["drift_ppm"].as_f64(),
            start_offset_s: c["initial_offset_s"].as_f64(),
            timestamp_resolution_s: c["timestamp_resolution_s"].as_f64().unwrap_or(8e-9),
            timestamp_jitter_s: c["timestamp_jitter"]["bound"].as_f64().unwrap_or(0.0),
            timestamp_point: match c["timestamp_point"].as_str().unwrap_or("phy") {
                "mac" => TimestampPoint::Mac,
                "software" => TimestampPoint::Software,
                _ => TimestampPoint::Phy,
            },
            drift_wander_ppm_per_s: c["drift_wander_ppm_per_s"].as_f64().unwrap_or(0.0),
        };
    }
    if let Some(sh) = nj.get("egress_shaper").filter(|v| v.is_object()) {
        node.egress_shaper = Some(ShaperSpec {
            rate_bps: sh["rate_bps"].as_f64().unwrap_or(1e9),
            burst_b: sh["burst_b"].as_f64().unwrap_or(1542.0),
        });
    }
    if let Some(h) = nj.get("host") {
        node.rx_processing_s = h["rx_processing"]["mean"].as_f64().unwrap_or(5e-6);
        node.reassembly_timeout_s = h["reassembly_timeout_s"].as_f64().unwrap_or(50e-3);
        node.reassembly_buffer_b = h["reassembly_buffer_b"].as_f64();
    }
    node.grandmaster_capable = nj["grandmaster_capable"].as_bool().unwrap_or(false);
    node.time_domain = nj["time_domain"].as_str().map(String::from);
    if let Some(p) = nj.get("power").filter(|v| v.is_object()) {
        node.power_on_s = p["on_at_s"].as_f64().unwrap_or(0.0);
        node.boot_time_s = p["boot_time_s"].as_f64().unwrap_or(0.0);
    }
    node
}

fn parse_port(pj: &Value) -> PortSpec {
    let mut p = PortSpec::new(pj["name"].as_str().unwrap_or("p0"));
    p.link_speed_bps = pj["link_speed_bps"].as_f64().unwrap_or(1e9);
    p.phy_tx_latency_s = pj["phy_tx_latency_s"].as_f64().unwrap_or(25e-9);
    p.phy_rx_latency_s = pj["phy_rx_latency_s"].as_f64().unwrap_or(25e-9);
    if let Some(vs) = pj["vlans"].as_array() {
        let parsed: Vec<u16> = vs
            .iter()
            .filter_map(|v| v.as_u64().map(|u| u as u16))
            .collect();
        if !parsed.is_empty() {
            p.vlans = parsed;
        }
    }
    if let Some(map) = pj["pcp_to_queue"].as_array() {
        for (i, v) in map.iter().take(8).enumerate() {
            p.pcp_to_queue[i] = v.as_u64().unwrap_or(i as u64) as u8;
        }
    }
    if let Some(qc) = pj["queue_capacity_b"].as_array() {
        for (i, v) in qc.iter().take(8).enumerate() {
            p.queue_capacity_b[i] = v.as_f64();
        }
    }
    p.mac = pj["mac"].as_str().map(String::from);
    p.ip = pj["ip"].as_str().map(String::from);
    p.allow = parse_allows(pj.get("allow"));
    p
}

fn parse_bridge(bj: &Value) -> BridgeSpec {
    let mut b = BridgeSpec::default();
    if !bj.is_object() {
        return b;
    }
    b.kind = match bj["kind"].as_str().unwrap_or("timeAware") {
        "transparent" => BridgeKind::Transparent,
        _ => BridgeKind::TimeAware,
    };
    b.forwarding = match bj["forwarding"].as_str().unwrap_or("storeAndForward") {
        "cutThrough" => ForwardingMode::CutThrough,
        _ => ForwardingMode::StoreAndForward,
    };
    b.fabric_latency_s = bj["fabric_latency_s"].as_f64().unwrap_or(2e-6);
    b.shared_buffer_b = bj["shared_buffer_b"].as_f64();
    b.multicast_entries = bj["multicast_entries"].as_u64().map(|u| u as u32);
    b.unknown_multicast = match bj["unknown_multicast"].as_str().unwrap_or("flood") {
        "drop" => UnknownMulticast::Drop,
        _ => UnknownMulticast::Flood,
    };
    b.loop_protection = match bj["loop_protection"].as_str().unwrap_or("none") {
        "stp" => LoopProtection::Stp,
        _ => LoopProtection::None,
    };
    if let Some(groups) = bj["l2"]["static_groups"].as_array() {
        for g in groups {
            b.static_groups.push(StaticGroupEntry {
                vid: g["vid"].as_u64().unwrap_or(1) as u16,
                group: g["mac"]
                    .as_str()
                    .or(g["group"].as_str())
                    .unwrap_or("")
                    .into(),
                ports: g["ports"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default(),
            });
        }
    }
    if let Some(rules) = bj["tcam_rules"].as_array() {
        for r in rules {
            let action = match r["action"]["kind"].as_str().unwrap_or("drop") {
                "redirect" => TcamAction::Redirect {
                    port: r["action"]["port"].as_str().unwrap_or("").into(),
                },
                "requeue" => TcamAction::Requeue {
                    queue: r["action"]["queue"].as_u64().unwrap_or(0) as u8,
                },
                _ => TcamAction::Drop,
            };
            b.tcam_rules.push(TcamRule {
                name: r["name"].as_str().unwrap_or("rule").into(),
                on_ports: r["on_ports"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default(),
                vlan: r["vlan"].as_u64().map(|u| u as u16),
                pcp: r["pcp"].as_u64().map(|u| u as u8),
                action,
            });
        }
    }
    if bj.get("management").is_some_and(|m| m.is_object()) {
        b.management = Some(ManagementCpuSpec::default());
    }
    b.allow = parse_allows(bj.get("allow"));
    b
}

fn parse_gptp(g: &Value, nodes: &[NodeSpec]) -> GptpDomainSpec {
    let gm = g["grandmaster"]
        .as_u64()
        .and_then(|idx| nodes.get(idx as usize).map(|n| n.name.clone()))
        .or_else(|| g["grandmaster"].as_str().map(String::from));
    let mut dom = GptpDomainSpec {
        name: g["name"].as_str().unwrap_or("gptp").into(),
        domain_number: g["domain_number"].as_u64().unwrap_or(0) as u8,
        grandmaster: gm,
        log_sync_interval: g["log_sync_interval"].as_i64().unwrap_or(-3) as i32,
        log_pdelay_req_interval: g["log_pdelay_req_interval"].as_i64().unwrap_or(0) as i32,
        sync_receipt_timeout: g["sync_receipt_timeout"].as_u64().unwrap_or(3) as u32,
        allowed_lost_responses: g["allowed_lost_responses"].as_u64().unwrap_or(3) as u32,
        neighbor_prop_delay_thresh_s: g["neighbor_prop_delay_thresh_s"].as_f64().unwrap_or(800e-9),
        as_capable_static: g["as_capable_static"].as_bool().unwrap_or(true),
        bmca_enabled: g["bmca_enabled"].as_bool().unwrap_or(false),
        servo: ServoSettings::default(),
    };
    if let Some(sv) = g.get("servo").filter(|v| v.is_object()) {
        dom.servo.kp = sv["kp"].as_f64().unwrap_or(dom.servo.kp);
        dom.servo.ki = sv["ki"].as_f64().unwrap_or(dom.servo.ki);
    }
    dom
}

fn parse_allows(v: Option<&Value>) -> Vec<Allow> {
    v.and_then(|a| a.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| {
                    Some(Allow {
                        check: x["check"].as_str()?.into(),
                        reason: x["reason"].as_str().unwrap_or("").into(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}
