//! Compact text parser for `.net.msysml` network definitions (plus JSON `NetSpec` passthrough).

use crate::net_spec::{
    Allow, BridgeKind, BridgeSpec, ForwardingMode, GptpDomainSpec, IpVersion, LinkSpec,
    LoopProtection, MipiChannelSpec, NetSpec, NodeKind, NodeSpec, PipelineSpec, PortSpec,
    RequirementSpec, ShaperSpec, SomeIpServiceSpec, StreamSpec, TcamAction, TcamRule, TraceLevel,
    TxPattern,
};

/// Parse either a JSON `NetSpec` (when input starts with `{`) or a declarative `net Name { ... }` file.
pub fn parse_network(text: &str) -> Result<NetSpec, String> {
    let trimmed = text.trim();
    if trimmed.starts_with('{') {
        return NetSpec::from_json(trimmed);
    }
    let lines = collect_net_lines(text);
    if lines.is_empty() {
        return Err("empty network definition".into());
    }
    let mut spec = NetSpec::new("Net");
    let mut i = 0usize;
    if let Some((ln, header)) = lines.get(i) {
        let toks = split_tokens(header);
        if toks.first().map(String::as_str) == Some("net") {
            spec.system = toks
                .get(1)
                .cloned()
                .ok_or_else(|| format!("line {ln}: expected network name after `net`"))?;
            i += 1;
        }
    }
    while i < lines.len() {
        if lines[i].1 == "}" {
            i += 1;
            continue;
        }
        i = apply_net_stmt(&lines, i, &mut spec)?;
    }
    Ok(spec)
}

fn collect_net_lines(text: &str) -> Vec<(usize, String)> {
    text.lines()
        .enumerate()
        .filter_map(|(i, l)| {
            let no_comment = l.split("//").next().unwrap_or("").trim();
            (!no_comment.is_empty()).then(|| (i + 1, no_comment.to_string()))
        })
        .collect()
}

fn apply_net_stmt(
    lines: &[(usize, String)],
    i: usize,
    spec: &mut NetSpec,
) -> Result<usize, String> {
    let (ln, line) = &lines[i];
    let toks = split_tokens(line);
    let kw = toks[0].as_str();
    match kw {
        "duration" => spec.duration_s = parse_time(&toks, 1, *ln)?,
        "warmup" => spec.warmup_s = parse_time(&toks, 1, *ln)?,
        "seed" => spec.seed = parse_num(&toks, 1, *ln)? as u64,
        "trace" => {
            spec.trace_level = match toks.get(1).map(String::as_str) {
                Some("summary") => TraceLevel::Summary,
                Some("full") => TraceLevel::Full,
                _ => TraceLevel::Events,
            };
        }
        "gptp" => parse_gptp_line(&toks, spec, *ln)?,
        "sensor" | "ecu" | "mcu" | "actuator" | "station" | "bridge" | "switch" => {
            let (kind, is_bridge) = match kw {
                "sensor" => (NodeKind::Sensor, false),
                "ecu" => (NodeKind::Ecu, false),
                "mcu" => (NodeKind::Mcu, false),
                "actuator" => (NodeKind::Actuator, false),
                "bridge" | "switch" => (NodeKind::Bridge, true),
                _ => (NodeKind::EndStation, false),
            };
            let (node, next) = parse_node_block(lines, i, kind, is_bridge)?;
            spec.nodes.push(node);
            return Ok(next);
        }
        "link" => spec.links.push(parse_link_line(&toks, *ln)?),
        "stream" => {
            let (stream, next) = parse_stream_block(lines, i)?;
            spec.streams.push(stream);
            return Ok(next);
        }
        "req" => spec.requirements.push(parse_req_line(&toks, *ln)?),
        "sync_domain" => spec.gptp_domains.push(parse_sync_domain_line(&toks, *ln)?),
        "mipi" => spec.mipi_channels.push(parse_mipi_line(&toks, *ln)?),
        "pipeline" => spec.pipelines.push(parse_pipeline_line(&toks, *ln)?),
        "service" => spec.services.push(parse_service_line(&toks, *ln)?),
        other => return Err(format!("line {ln}: unknown network keyword `{other}`")),
    }
    Ok(i + 1)
}

fn parse_sync_domain_line(toks: &[String], ln: usize) -> Result<GptpDomainSpec, String> {
    let mut dom = GptpDomainSpec {
        name: toks
            .get(1)
            .cloned()
            .ok_or_else(|| format!("line {ln}: sync_domain needs name"))?,
        ..GptpDomainSpec::default()
    };
    let mut k = 2;
    while k < toks.len() {
        match toks[k].as_str() {
            "domain" => {
                dom.domain_number = parse_num(toks, k + 1, ln)? as u8;
                k += 2;
            }
            "gm" => {
                dom.grandmaster = toks.get(k + 1).cloned();
                k += 2;
            }
            "log_sync" => {
                dom.log_sync_interval = parse_num(toks, k + 1, ln)? as i32;
                k += 2;
            }
            _ => k += 1,
        }
    }
    Ok(dom)
}

fn parse_mipi_line(toks: &[String], ln: usize) -> Result<MipiChannelSpec, String> {
    let name = toks
        .get(1)
        .cloned()
        .ok_or_else(|| format!("line {ln}: mipi needs name"))?;
    let (mut camera, mut ecu, mut port) = (String::new(), String::new(), "csi0".to_string());
    let (mut fps, mut transfer_s, mut fifo_depth) = (30.0, 0.026_666_667, 4usize);
    let mut k = 2;
    while k < toks.len() {
        match toks[k].as_str() {
            "from" => {
                camera = toks.get(k + 1).cloned().unwrap_or_default();
                k += 2;
            }
            "to" => {
                let dst = toks.get(k + 1).cloned().unwrap_or_default();
                if let Some((e, p)) = dst.split_once('.') {
                    ecu = e.into();
                    port = p.into();
                } else {
                    ecu = dst;
                }
                k += 2;
            }
            "fps" => {
                fps = parse_num(toks, k + 1, ln)?;
                k += 2;
            }
            "transfer" => {
                transfer_s = parse_time(toks, k + 1, ln)?;
                k += 2;
            }
            "fifo" => {
                fifo_depth = parse_num(toks, k + 1, ln)? as usize;
                k += 2;
            }
            _ => k += 1,
        }
    }
    Ok(MipiChannelSpec {
        name,
        camera,
        ecu,
        port,
        fps,
        frame_bytes: 2_073_600,
        transfer_s,
        fifo_depth,
    })
}

fn parse_pipeline_line(toks: &[String], ln: usize) -> Result<PipelineSpec, String> {
    let name = toks
        .get(1)
        .cloned()
        .ok_or_else(|| format!("line {ln}: pipeline needs name"))?;
    let (mut ecu, mut emit_stream) = (String::new(), None);
    let mut trigger_inputs = Vec::new();
    let (mut processing_s, mut max_in_flight) = (0.002, 2usize);
    let mut k = 2;
    while k < toks.len() {
        match toks[k].as_str() {
            "on" => {
                ecu = toks.get(k + 1).cloned().unwrap_or_default();
                k += 2;
            }
            "in" => {
                if let Some(v) = toks.get(k + 1) {
                    trigger_inputs.extend(v.split(',').map(String::from));
                }
                k += 2;
            }
            "emit" => {
                emit_stream = toks.get(k + 1).cloned();
                k += 2;
            }
            "proc" => {
                processing_s = parse_time(toks, k + 1, ln)?;
                k += 2;
            }
            "inflight" => {
                max_in_flight = parse_num(toks, k + 1, ln)? as usize;
                k += 2;
            }
            _ => k += 1,
        }
    }
    Ok(PipelineSpec {
        name,
        ecu,
        trigger_inputs,
        emit_stream,
        processing_s,
        max_in_flight,
    })
}

fn parse_service_line(toks: &[String], ln: usize) -> Result<SomeIpServiceSpec, String> {
    let name = toks
        .get(1)
        .cloned()
        .ok_or_else(|| format!("line {ln}: service needs name"))?;
    let (mut service_id, mut provider) = (1u16, String::new());
    let mut subscribers = Vec::new();
    let (mut offer_at_s, mut find_at_s) = (0.0, 0.0);
    let mut k = 2;
    while k < toks.len() {
        match toks[k].as_str() {
            "id" => {
                service_id = parse_num(toks, k + 1, ln)? as u16;
                k += 2;
            }
            "provider" => {
                provider = toks.get(k + 1).cloned().unwrap_or_default();
                k += 2;
            }
            "subs" => {
                if let Some(v) = toks.get(k + 1) {
                    subscribers.extend(v.split(',').map(String::from));
                }
                k += 2;
            }
            "offer_at" => {
                offer_at_s = parse_time(toks, k + 1, ln)?;
                k += 2;
            }
            "find_at" => {
                find_at_s = parse_time(toks, k + 1, ln)?;
                k += 2;
            }
            _ => k += 1,
        }
    }
    Ok(SomeIpServiceSpec {
        name,
        service_id,
        provider,
        subscribers,
        offer_at_s,
        find_at_s,
    })
}

fn split_tokens(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_str = false;
    for ch in line.chars() {
        if ch == '"' {
            in_str = !in_str;
            cur.push(ch);
            continue;
        }
        if in_str {
            cur.push(ch);
            continue;
        }
        if ch.is_whitespace() || matches!(ch, ',' | ';') {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else if matches!(ch, '{' | '}' | '[' | ']' | ':') {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            out.push(ch.to_string());
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn parse_num(toks: &[String], idx: usize, ln: usize) -> Result<f64, String> {
    toks.get(idx)
        .ok_or_else(|| format!("line {ln}: expected number"))?
        .replace('_', "")
        .parse::<f64>()
        .map_err(|_| format!("line {ln}: invalid number `{}`", toks[idx]))
}

fn unit_scale_time(u: &str) -> Option<f64> {
    match u.trim_matches(|c| c == '[' || c == ']') {
        "s" => Some(1.0),
        "ms" => Some(1e-3),
        "us" | "µs" => Some(1e-6),
        "ns" => Some(1e-9),
        _ => None,
    }
}

fn parse_time(toks: &[String], idx: usize, ln: usize) -> Result<f64, String> {
    let val = parse_num(toks, idx, ln)?;
    let unit_tok = if toks.get(idx + 1).map(String::as_str) == Some("[") {
        toks.get(idx + 2)
    } else {
        toks.get(idx + 1)
    };
    if let Some(u) = unit_tok.and_then(|s| unit_scale_time(s)) {
        Ok(val * u)
    } else {
        Ok(val)
    }
}

fn parse_rate_bps(toks: &[String], idx: usize, ln: usize) -> Result<f64, String> {
    let val = parse_num(toks, idx, ln)?;
    let mult = match toks.get(idx + 1).map(|s| s.to_ascii_lowercase()) {
        Some(u) if u.contains("gbps") => 1e9,
        Some(u) if u.contains("mbps") => 1e6,
        Some(u) if u.contains("kbps") => 1e3,
        _ => 1.0,
    };
    Ok(val * mult)
}

fn parse_allow(toks: &[String], start: usize) -> Option<Allow> {
    let raw = toks.get(start)?.trim_matches('"');
    let (check, reason) = raw.split_once(':')?;
    Some(Allow {
        check: check.trim().into(),
        reason: reason.trim().into(),
    })
}

fn parse_gptp_line(toks: &[String], spec: &mut NetSpec, ln: usize) -> Result<(), String> {
    let mut k = 1;
    while k < toks.len() {
        match toks[k].as_str() {
            "grandmaster" => {
                spec.gptp.grandmaster = toks.get(k + 1).cloned();
                k += 2;
            }
            "sync_interval" => {
                let s = parse_time(toks, k + 1, ln)?;
                spec.gptp.log_sync_interval = s.max(1e-4).log2().round() as i32;
                k += 3;
            }
            "kp" => {
                spec.gptp.servo.kp = parse_num(toks, k + 1, ln)?;
                k += 2;
            }
            "ki" => {
                spec.gptp.servo.ki = parse_num(toks, k + 1, ln)?;
                k += 2;
            }
            _ => k += 1,
        }
    }
    Ok(())
}

fn parse_node_header_ports(toks: &[String], ln: usize) -> Result<(Vec<PortSpec>, bool), String> {
    let mut ports = Vec::new();
    let has_open = toks.iter().any(|t| t == "{");
    let Some(lb) = toks.iter().position(|t| t == "[") else {
        return Ok((ports, has_open));
    };
    let rb = toks
        .iter()
        .position(|t| t == "]")
        .ok_or_else(|| format!("line {ln}: missing `]` in port list"))?;
    let inner = &toks[lb + 1..rb];
    let mut names = Vec::new();
    let mut speed = 1_000_000_000.0;
    let mut vlans = Vec::new();
    let mut k = 0;
    while k < inner.len() {
        match inner[k].as_str() {
            ":" => {
                speed = parse_rate_bps(inner, k + 1, ln)?;
                k += 3;
            }
            "vlan" => {
                vlans.push(parse_num(inner, k + 1, ln)? as u16);
                k += 2;
            }
            "shaper" => {
                // handled separately by caller
                k += 3;
            }
            t => {
                if !matches!(t, "mbps" | "gbps" | "kbps" | "Mbps" | "Gbps" | "Kbps") {
                    names.push(t.to_string());
                }
                k += 1;
            }
        }
    }
    if vlans.is_empty() {
        vlans.push(1);
    }
    for n in names {
        let mut p = PortSpec::new(n);
        p.link_speed_bps = speed;
        p.vlans = vlans.clone();
        p.native_vlan = vlans[0];
        ports.push(p);
    }
    Ok((ports, has_open))
}

fn parse_node_block(
    lines: &[(usize, String)],
    start: usize,
    kind: NodeKind,
    is_bridge: bool,
) -> Result<(NodeSpec, usize), String> {
    let (ln, line) = &lines[start];
    let toks = split_tokens(line);
    let name = toks
        .get(1)
        .cloned()
        .ok_or_else(|| format!("line {ln}: expected node name"))?;
    let (ports, has_open) = parse_node_header_ports(&toks, *ln)?;
    let mut node = if is_bridge {
        NodeSpec::bridge(name, ports, BridgeSpec::default())
    } else {
        NodeSpec::end_station(name, kind, ports)
    };
    if let Some(pos) = toks.iter().position(|t| t == "shaper") {
        let rate = parse_rate_bps(&toks, pos + 1, *ln)?;
        node.egress_shaper = Some(ShaperSpec {
            rate_bps: rate,
            burst_b: 1542.0,
        });
    }
    if !has_open {
        return Ok((node, start + 1));
    }
    let mut i = start + 1;
    while i < lines.len() && lines[i].1 != "}" {
        let (bln, bline) = &lines[i];
        let bt = split_tokens(bline);
        apply_node_body_line(&bt, &mut node, *bln)?;
        i += 1;
    }
    Ok((node, (i + 1).min(lines.len())))
}

fn apply_node_body_line(bt: &[String], node: &mut NodeSpec, ln: usize) -> Result<(), String> {
    match bt[0].as_str() {
        "kind" | "forwarding" | "shared_buffer" | "loop_protection" | "rule" | "management" => {
            apply_bridge_line(bt, node, ln)?;
        }
        "queue_capacity" => {
            let cap = parse_num(bt, 1, ln)?;
            for p in &mut node.ports {
                p.queue_capacity_b = [Some(cap); 8];
            }
        }
        "drift_ppm" => node.clock.drift_ppm = Some(parse_num(bt, 1, ln)?),
        "start_offset" => node.clock.start_offset_s = Some(parse_time(bt, 1, ln)?),
        "shaper" => {
            node.egress_shaper = Some(ShaperSpec {
                rate_bps: parse_rate_bps(bt, 1, ln)?,
                burst_b: 1542.0,
            });
        }
        "allow" => {
            if let Some(a) = parse_allow(bt, 1) {
                if let Some(b) = node.bridge.as_mut() {
                    b.allow.push(a);
                } else if let Some(p) = node.ports.first_mut() {
                    p.allow.push(a);
                }
            }
        }
        "port" => apply_port_line(bt, node, ln)?,
        other => return Err(format!("line {ln}: unknown node directive `{other}`")),
    }
    Ok(())
}

fn apply_bridge_line(bt: &[String], node: &mut NodeSpec, ln: usize) -> Result<(), String> {
    let Some(b) = node.bridge.as_mut() else {
        return Ok(());
    };
    match bt[0].as_str() {
        "kind" => {
            b.kind = if bt.get(1).map(String::as_str) == Some("transparent") {
                BridgeKind::Transparent
            } else {
                BridgeKind::TimeAware
            };
        }
        "forwarding" => {
            b.forwarding = if bt.get(1).map(String::as_str) == Some("cut_through") {
                ForwardingMode::CutThrough
            } else {
                ForwardingMode::StoreAndForward
            };
        }
        "shared_buffer" => b.shared_buffer_b = Some(parse_num(bt, 1, ln)?),
        "loop_protection" => {
            b.loop_protection = if bt.get(1).map(String::as_str) == Some("stp") {
                LoopProtection::Stp
            } else {
                LoopProtection::None
            };
        }
        "rule" => b.tcam_rules.push(parse_tcam_rule(bt, ln)?),
        "management" => {
            let cap = if bt.len() > 1 {
                parse_num(bt, 1, ln)?
            } else {
                2000.0
            };
            b.management_capacity_mps = Some(cap);
        }
        _ => {}
    }
    Ok(())
}

fn apply_port_line(bt: &[String], node: &mut NodeSpec, ln: usize) -> Result<(), String> {
    if let Some(pn) = bt.get(1) {
        if let Some(p) = node.port_mut(pn) {
            if let Some(pos) = bt.iter().position(|t| t == "vlan") {
                p.vlans = vec![parse_num(bt, pos + 1, ln)? as u16];
                p.native_vlan = p.vlans[0];
            }
            if let Some(pos) = bt.iter().position(|t| t == "mac") {
                p.mac = bt.get(pos + 1).map(|s| s.trim_matches('"').to_string());
            }
            if let Some(pos) = bt.iter().position(|t| t == "ip") {
                p.ip = bt.get(pos + 1).map(|s| s.trim_matches('"').to_string());
            }
        }
    }
    Ok(())
}

fn parse_tcam_rule(bt: &[String], ln: usize) -> Result<TcamRule, String> {
    let name = bt
        .get(1)
        .cloned()
        .ok_or_else(|| format!("line {ln}: expected rule name"))?;
    let mut on_ports = Vec::new();
    if let (Some(lb), Some(rb)) = (
        bt.iter().position(|t| t == "["),
        bt.iter().position(|t| t == "]"),
    ) {
        on_ports = bt[lb + 1..rb].to_vec();
    }
    let vlan = bt
        .iter()
        .position(|t| t == "vlan")
        .map(|p| parse_num(bt, p + 1, ln).map(|v| v as u16))
        .transpose()?;
    let pcp = bt
        .iter()
        .position(|t| t == "pcp")
        .map(|p| parse_num(bt, p + 1, ln).map(|v| v as u8))
        .transpose()?;
    let action_pos = bt
        .iter()
        .position(|t| t == "->")
        .ok_or_else(|| format!("line {ln}: expected `-> <action>` in rule"))?;
    let action = match bt.get(action_pos + 1).map(String::as_str) {
        Some("drop") => TcamAction::Drop,
        Some("redirect") => TcamAction::Redirect {
            port: bt
                .get(action_pos + 2)
                .cloned()
                .ok_or_else(|| format!("line {ln}: expected target port after `redirect`"))?,
        },
        Some("requeue") => TcamAction::Requeue {
            queue: parse_num(bt, action_pos + 2, ln)? as u8,
        },
        other => return Err(format!("line {ln}: unknown TCAM action `{other:?}`")),
    };
    Ok(TcamRule {
        name,
        on_ports,
        vlan,
        pcp,
        action,
    })
}

fn parse_link_line(toks: &[String], ln: usize) -> Result<LinkSpec, String> {
    let name = toks
        .get(1)
        .cloned()
        .ok_or_else(|| format!("line {ln}: expected link name"))?;
    let arrow = toks
        .iter()
        .position(|t| t == "<->" || t == "--")
        .ok_or_else(|| format!("line {ln}: expected `<->` in link `{name}`"))?;
    let (a_node, a_port) = split_ep(&toks[arrow - 1], ln)?;
    let (b_node, b_port) = split_ep(&toks[arrow + 1], ln)?;
    let delay = toks
        .iter()
        .position(|t| t == "delay")
        .map(|p| parse_time(toks, p + 1, ln))
        .transpose()?
        .unwrap_or(25e-9);
    let mut allow = Vec::new();
    if let Some(p) = toks.iter().position(|t| t == "allow") {
        if let Some(a) = parse_allow(toks, p + 1) {
            allow.push(a);
        }
    }
    Ok(LinkSpec {
        name,
        a_node,
        a_port,
        b_node,
        b_port,
        delay_ab_s: delay,
        delay_ba_s: delay,
        bit_error_rate: 0.0,
        connected_at_s: 0.0,
        disconnected_at_s: None,
        reconnected_at_s: None,
        link_up_time_s: 0.0,
        allow,
    })
}

fn split_ep(ep: &str, ln: usize) -> Result<(String, String), String> {
    let (n, p) = ep
        .split_once('.')
        .ok_or_else(|| format!("line {ln}: expected `node.port`, got `{ep}`"))?;
    Ok((n.to_string(), p.to_string()))
}

fn opt_tok_num(toks: &[String], key: &str, ln: usize) -> Result<Option<f64>, String> {
    toks.iter()
        .position(|t| t == key)
        .map(|p| parse_num(toks, p + 1, ln))
        .transpose()
}

fn parse_stream_block(
    lines: &[(usize, String)],
    start: usize,
) -> Result<(StreamSpec, usize), String> {
    let (ln, line) = &lines[start];
    let toks = split_tokens(line);
    let name = toks
        .get(1)
        .cloned()
        .ok_or_else(|| format!("line {ln}: expected stream name"))?;
    let arrow = toks
        .iter()
        .position(|t| t == "->")
        .ok_or_else(|| format!("line {ln}: expected `->` in stream `{name}`"))?;
    let (from_node, from_port) = split_ep(&toks[arrow - 1], *ln)?;
    let (to_node, to_port) = split_ep(&toks[arrow + 1], *ln)?;
    let vlan = opt_tok_num(&toks, "vlan", *ln)?.unwrap_or(1.0) as u16;
    let pcp = opt_tok_num(&toks, "pcp", *ln)?.unwrap_or(0.0) as u8;
    let mut s = StreamSpec {
        name,
        from_node,
        from_port,
        to_node,
        to_port,
        vlan,
        pcp,
        bytes_per_frame: 1400.0,
        udp_payload_b: 1400.0,
        period_s: 0.01,
        phase_s: 0.0,
        pattern: TxPattern::Paced,
        active_fraction: 1.0,
        lines_per_frame: 16,
        ip: IpVersion::Ipv4,
        mtu: 1500,
        deadline_s: None,
        group: None,
        broadcast: false,
        allow: Vec::new(),
    };
    if !toks.iter().any(|t| t == "{") {
        return Ok((s, start + 1));
    }
    let mut i = start + 1;
    while i < lines.len() && lines[i].1 != "}" {
        let (sln, sline) = &lines[i];
        apply_stream_body_line(&split_tokens(sline), &mut s, *sln)?;
        i += 1;
    }
    Ok((s, (i + 1).min(lines.len())))
}

fn apply_stream_body_line(st: &[String], s: &mut StreamSpec, sln: usize) -> Result<(), String> {
    match st[0].as_str() {
        "bytes" => s.bytes_per_frame = parse_num(st, 1, sln)?,
        "udp_payload" => s.udp_payload_b = parse_num(st, 1, sln)?,
        "period" => s.period_s = parse_time(st, 1, sln)?,
        "phase" => s.phase_s = parse_time(st, 1, sln)?,
        "deadline" => s.deadline_s = Some(parse_time(st, 1, sln)?),
        "active_fraction" => s.active_fraction = parse_num(st, 1, sln)?,
        "lines" => s.lines_per_frame = parse_num(st, 1, sln)? as u32,
        "group" => s.group = st.get(1).map(|g| g.trim_matches('"').to_string()),
        "broadcast" => s.broadcast = true,
        "ip" => {
            s.ip = if st.get(1).map(String::as_str) == Some("v6") {
                IpVersion::Ipv6
            } else {
                IpVersion::Ipv4
            };
        }
        "pattern" => {
            s.pattern = match st.get(1).map(String::as_str) {
                Some("singleBurst") | Some("single_burst") => TxPattern::SingleBurst,
                Some("perLineBurst") | Some("per_line_burst") => TxPattern::PerLineBurst,
                _ => TxPattern::Paced,
            };
        }
        other => return Err(format!("line {sln}: unknown stream directive `{other}`")),
    }
    Ok(())
}

fn parse_req_line(toks: &[String], ln: usize) -> Result<RequirementSpec, String> {
    let id = toks
        .get(1)
        .cloned()
        .ok_or_else(|| format!("line {ln}: expected requirement id"))?;
    let kind_pos = if toks.get(2).map(String::as_str) == Some(":") {
        3
    } else {
        2
    };
    match toks.get(kind_pos).map(String::as_str) {
        Some("sync_accuracy") => {
            let max_offset_s = toks
                .iter()
                .position(|t| t == "max_offset")
                .map(|p| parse_time(toks, p + 1, ln))
                .transpose()?
                .unwrap_or(1e-6);
            let settle_time_s = toks
                .iter()
                .position(|t| t == "settle")
                .map(|p| parse_time(toks, p + 1, ln))
                .transpose()?
                .unwrap_or(0.5);
            Ok(RequirementSpec::SyncAccuracy {
                id,
                max_offset_s,
                settle_time_s,
            })
        }
        Some("stream_deadline") => {
            let stream = toks
                .get(kind_pos + 1)
                .cloned()
                .ok_or_else(|| format!("line {ln}: expected stream name"))?;
            let max_loss_ratio = toks
                .iter()
                .position(|t| t == "max_loss")
                .map(|p| parse_num(toks, p + 1, ln))
                .transpose()?
                .unwrap_or(0.0);
            Ok(RequirementSpec::StreamDeadline {
                id,
                stream,
                max_loss_ratio,
            })
        }
        other => Err(format!("line {ln}: unknown requirement kind `{other:?}`")),
    }
}
