//! The nodes of a network text: end stations and switches.

use super::*;

/// The two bytes that say that a VLAN tag follows; at this offset in a frame.
const TAG: ([u8; 2], u16) = ([0x81, 0x00], 12);

/// `ecu name [ports] { ... }`, after its first word.
pub(super) fn read(
    s: &Statement,
    mut line: Line,
    kind: ImportedDevice,
    net: &mut Network,
    later: &mut Later,
) -> Result<(), String> {
    let name = later.new_name(&mut line, "node name")?;
    let mut node = Node::new(kind);
    if line.take("[") {
        node.ports(&mut line)?;
    }
    line.end()?;
    for s in s.body() {
        s.no_body()?;
        let mut line = s.read();
        let word = line.word().unwrap_or_default().to_string();
        node.directive(&word, &mut line)?;
        line.end()?;
    }
    match node.device {
        ImportedDevice::Bridge(d) => net.add_node(&name, d),
        ImportedDevice::Sensor(d) => net.add_node(&name, d),
        ImportedDevice::Ecu(d) => net.add_node(&name, d),
        ImportedDevice::Mcu(d) => net.add_node(&name, d),
        ImportedDevice::Actuator(d) => net.add_node(&name, d),
        ImportedDevice::Station(d) => net.add_node(&name, d),
    };
    Ok(())
}

struct Node {
    device: ImportedDevice,
}

impl Node {
    /// ECUs and microcontrollers can keep the time of a network that names no grandmaster.
    fn new(device: ImportedDevice) -> Self {
        let mut node = Node { device };
        if matches!(node.device, ImportedDevice::Ecu(_) | ImportedDevice::Mcu(_)) {
            if let Some(station) = node.station() {
                station.grandmaster_capable = true;
            }
        }
        node
    }

    fn station(&mut self) -> Option<&mut EndStation> {
        match &mut self.device {
            ImportedDevice::Bridge(_) => None,
            ImportedDevice::Sensor(d) => Some(&mut d.station),
            ImportedDevice::Ecu(d) => Some(&mut d.station),
            ImportedDevice::Mcu(d) => Some(&mut d.station),
            ImportedDevice::Actuator(d) => Some(&mut d.station),
            ImportedDevice::Station(d) => Some(d),
        }
    }

    /// `p1 p2: 1 Gbps vlan 100 vlan 200 shaper 400 Mbps]`: ports with one speed and the same
    /// VLANs, of which the first is the one of untagged frames.
    fn ports(&mut self, line: &mut Line) -> Result<(), String> {
        let mut all = EthPort::default();
        let mut vlans = Vec::new();
        let mut names: Vec<String> = Vec::new();
        while !line.take("]") {
            if line.take(":") {
                all.link_speed_bps = line.rate("a port's speed")?;
            } else if line.take("vlan") {
                vlans.push(line.vlan()?);
            } else if line.take("shaper") {
                self.shape(line)?;
            } else if !line.take(",") {
                let name = line.name("a port name, `vlan`, `shaper` or `]`")?;
                if names.contains(&name) {
                    return Err(line.error(format!("two ports `{name}`")));
                }
                names.push(name);
            }
        }
        set_vlans(&mut all, vlans);
        let named = |name| EthPort {
            name,
            ..all.clone()
        };
        let mut ports: Vec<_> = names.into_iter().map(named).collect();
        if ports.is_empty() {
            return Err(line.error("`[ ]` names no port"));
        }
        if let ImportedDevice::Bridge(bridge) = &mut self.device {
            bridge.ports = ports;
        } else if let Some(station) = self.station() {
            let main = ports.iter().position(|p| p.name == "eth").unwrap_or(0);
            station.eth = ports.remove(main);
            station.other_ports = ports;
        }
        Ok(())
    }

    fn shape(&mut self, line: &mut Line) -> Result<(), String> {
        let rate = line.rate("shaper")?;
        match self.station() {
            Some(station) => station.nic.shaping_rate_bps = Some(rate),
            None => return Err(line.error("a switch has no `shaper`; its talkers have")),
        }
        Ok(())
    }

    /// `processor cores 2 memory 64000000 receive 5 us send 5 us copy 8 Gbps`; what is left out
    /// is as in the library.
    fn processor(&mut self, line: &mut Line) -> Result<(), String> {
        let mut processor = Processor::default();
        while let Some(word) = line.word().map(str::to_string) {
            match word.as_str() {
                "cores" => {
                    let cores = Some(line.whole("cores", 1, u32::MAX)?);
                    match &mut self.device {
                        ImportedDevice::Ecu(ecu) => ecu.cores = cores,
                        ImportedDevice::Mcu(mcu) => mcu.cores = cores,
                        _ => return Err(line.error("only an ecu or mcu has `cores`")),
                    }
                }
                "memory" => processor.memory_b = Bytes(line.positive("memory")?),
                "receive" => processor.receive_work.mean = line.span("receive")?,
                "send" => processor.send_work.mean = line.span("send")?,
                "copy" => processor.copy_rate_bps = Some(line.rate("copy")?),
                _ => {
                    let known = "cores, memory, receive, send, copy";
                    return Err(line.unknown("word", &word, known));
                }
            }
        }
        match self.station() {
            Some(station) => station.processor = Some(processor),
            None => return Err(line.error("a switch has `management`, not a `processor`")),
        }
        Ok(())
    }

    fn directive(&mut self, word: &str, line: &mut Line) -> Result<(), String> {
        let device = self.device.device_mut();
        match word {
            "drift_ppm" => {
                device.ports_and_clock().1.drift_ppm = Some(line.number("drift_ppm")?);
            }
            "start_offset" => {
                device.ports_and_clock().1.start_offset_s = Some(line.time("start_offset")?);
            }
            "port" => port(line, device.ports_and_clock().0)?,
            "shaper" => self.shape(line)?,
            "processor" => self.processor(line)?,
            "queue_capacity" => {
                let capacity = Some(Bytes(line.positive("queue_capacity")?));
                match &mut self.device {
                    ImportedDevice::Bridge(b) => b.egress.queue_capacity_b = capacity,
                    _ => {
                        if let Some(station) = self.station() {
                            station.egress.queue_capacity_b = capacity;
                        }
                    }
                }
            }
            "allow" => {
                let allow = allow(line)?;
                match &mut self.device {
                    ImportedDevice::Bridge(b) => b.allow.push(allow),
                    _ => {
                        if let Some(station) = self.station() {
                            station.eth.allow.push(allow);
                        }
                    }
                }
            }
            _ => match &mut self.device {
                ImportedDevice::Bridge(b) => bridge(word, line, b)?,
                _ => {
                    let known = "drift_ppm, start_offset, port, shaper, processor, \
                                 queue_capacity, allow";
                    return Err(line.unknown("node directive", word, known));
                }
            },
        }
        Ok(())
    }
}

fn set_vlans(port: &mut EthPort, vlans: Vec<u16>) {
    if let Some(first) = vlans.first() {
        port.native_vlan = *first;
        port.vlans = vlans;
    }
}

/// `port eth vlan 100 mac "02:00:00:00:00:01" ip "10.0.0.1"`
fn port(line: &mut Line, ports: Vec<&mut EthPort>) -> Result<(), String> {
    let name = line.name("the name of a port")?;
    let port = ports.into_iter().find(|p| p.name == name);
    let port = port.ok_or_else(|| line.error(format!("the node has no port `{name}`")))?;
    let mut vlans = Vec::new();
    while let Some(word) = line.word().map(str::to_string) {
        match word.as_str() {
            "vlan" => vlans.push(line.vlan()?),
            "rate" => port.link_speed_bps = line.rate("port rate")?,
            "frame_limits" => port.frame_size_limits = Some(line.json("frame_limits")?),
            "mac" => {
                let text = line.text("a MAC address in quotes")?;
                let mac = crate::check::parse_mac(&text);
                let wrong = || line.error(format!("`{text}` is not a MAC address"));
                port.mac = Some(mac.ok_or_else(wrong)?);
            }
            "ip" => {
                let text = line.text("an IP address")?;
                let wrong = |_| line.error(format!("`{text}` is not an IP address"));
                port.ip = Some(text.parse().map_err(wrong)?);
            }
            _ => return Err(line.unknown("word", &word, "vlan, rate, frame_limits, mac, ip")),
        }
    }
    set_vlans(port, vlans);
    Ok(())
}

fn bridge(word: &str, line: &mut Line, b: &mut Bridge) -> Result<(), String> {
    match word {
        "kind" => {
            let kinds = [
                ("time_aware", BridgeKind::TimeAware),
                ("transparent", BridgeKind::Transparent),
            ];
            b.kind = line.choice("kind", &kinds)?;
        }
        "forwarding" => {
            let modes = [
                ("store_and_forward", ForwardingMode::StoreAndForward),
                ("cut_through", ForwardingMode::CutThrough),
            ];
            b.forwarding = line.choice("forwarding", &modes)?;
        }
        "loop_protection" => {
            let kinds = [
                ("none", LoopProtection::None),
                ("stp", LoopProtection::Stp),
                ("rstp", LoopProtection::Rstp),
                ("mstp", LoopProtection::Mstp),
                ("erps", LoopProtection::Erps),
            ];
            b.loop_protection = line.choice("loop_protection", &kinds)?;
        }
        "shared_buffer" => b.shared_buffer_b = Some(Bytes(line.positive("shared_buffer")?)),
        "management" => management(line, b.management.get_or_insert_default())?,
        "multicast_control" | "multicast_entries" | "unknown_multicast" => {
            multicast(word, line, b)?;
        }
        "management_port" => {
            let port = line.name("the name of the internal port")?;
            b.management.get_or_insert_default().port = port;
        }
        "l2_tables" => b.l2 = Some(line.json("l2_tables")?),
        "rule" => {
            let rule = rule(line, &b.ports)?;
            add_rule(line, b, rule)?;
        }
        "tcam_entry" => {
            let entry = line.json("tcam_entry")?;
            add_rule(line, b, entry)?;
        }
        _ => {
            let known = "kind, forwarding, loop_protection, shared_buffer, management, \
                         management_port, multicast_control, multicast_entries, unknown_multicast, l2_tables, tcam_entry, rule, \
                         drift_ppm, start_offset, port, queue_capacity, allow";
            return Err(line.unknown("node directive", word, known));
        }
    }
    Ok(())
}

fn add_rule(line: &Line, b: &mut Bridge, rule: TcamRule) -> Result<(), String> {
    if b.tcam.iter().any(|r| r.name == rule.name) {
        return Err(line.error(format!("two rules `{}`", rule.name)));
    }
    b.tcam.push(rule);
    Ok(())
}

/// `management 2000`: a controller that handles 2000 gPTP messages per second, in or out.
/// Without a number it has the times of the library.
fn management(line: &mut Line, management: &mut SwitchManagement) -> Result<(), String> {
    if line.end().is_err() {
        let message = Dist {
            mean: Seconds(1.0 / line.positive("the messages per second of `management`")?),
            ..Dist::default()
        };
        management.ptp_receive = message;
        management.ptp_transmit = message;
    }
    Ok(())
}

/// What a switch does with the frames of groups.
fn multicast(word: &str, line: &mut Line, b: &mut Bridge) -> Result<(), String> {
    match word {
        "multicast_entries" => {
            b.multicast_entries = Some(line.whole("multicast_entries", 0, u32::MAX)?);
        }
        "unknown_multicast" => {
            let kinds = [
                ("flood", UnknownMulticast::Flood),
                ("drop", UnknownMulticast::Drop),
            ];
            b.unknown_multicast = line.choice("unknown_multicast", &kinds)?;
        }
        _ => {
            b.management.get_or_insert_default().multicast = Some(multicast_control(line)?);
        }
    }
    Ok(())
}

/// `multicast_control memory 4096 query_interval 10 s max_response 1 s software`: the controller
/// directs multicast. What is not given has the value of the library.
fn multicast_control(line: &mut Line) -> Result<MulticastControl, String> {
    let mut control = MulticastControl::default();
    while line.end().is_err() {
        let word = line.word().unwrap_or_default().to_string();
        match word.as_str() {
            "memory" => control.memory_b = Bytes(line.positive("memory")?),
            "query_interval" => control.query_interval_s = line.span("query_interval")?,
            "max_response" => control.max_response_s = line.span("max_response")?,
            "software" => control.software_forwarding = true,
            _ => {
                let known = "memory, query_interval, max_response, software";
                return Err(line.unknown("word of multicast_control", &word, known));
            }
        }
    }
    Ok(control)
}

/// `rule name [ports] vlan 100 pcp 5 -> drop`: what does not name a port, VLAN or priority takes
/// them all. The first rule that takes a frame decides. `rule name [ports] egress [ports] ..` is
/// for frames that go out, on the second ports.
fn rule(line: &mut Line, ports: &[EthPort]) -> Result<TcamRule, String> {
    let name = line.name("rule name")?;
    let ingress_ports = rule_ports(line, ports)?;
    let mut stage = TcamStage::Ingress;
    let mut egress_ports = Vec::new();
    if line.take("egress") {
        stage = TcamStage::Egress;
        egress_ports = rule_ports(line, ports)?;
    }
    let (mut vlan, mut pcp, mut gptp) = (None, None, false);
    while !line.take("->") {
        if line.take("vlan") {
            vlan = Some(line.vlan()?);
        } else if line.take("pcp") {
            pcp = Some(line.whole("pcp", 0, 7u8)?);
        } else if line.take("gptp") {
            gptp = true;
        } else {
            line.expect("->` with an action, or `vlan`, `pcp` or `gptp")?;
        }
    }
    let (action, edits) = rule_actions(line, ports)?;
    let (offset, value, mask) = tag_match(vlan, pcp, gptp);
    Ok(TcamRule {
        name,
        stage,
        egress_ports,
        edits,
        ingress_ports,
        offset,
        value,
        mask,
        action,
        ..TcamRule::default()
    })
}

fn port_of(port: String, line: &Line, ports: &[EthPort]) -> Result<String, String> {
    match ports.iter().any(|p| p.name == port) {
        true => Ok(port),
        false => Err(line.error(format!("the switch has no port `{port}`"))),
    }
}

/// `[p1 p2]`, or nothing.
fn rule_ports(line: &mut Line, ports: &[EthPort]) -> Result<Vec<String>, String> {
    let mut named = Vec::new();
    if line.take("[") {
        while !line.take("]") {
            if !line.take(",") {
                let port = line.name("a port or `]`")?;
                named.push(port_of(port, line, ports)?);
            }
        }
    }
    Ok(named)
}

/// `set vlan 200 set dscp 46 requeue 7`: changes to the frame, and at most one action.
fn rule_actions(
    line: &mut Line,
    ports: &[EthPort],
) -> Result<(TcamAction, Vec<PacketEdit>), String> {
    let (mut action, mut edits) = (None, Vec::new());
    while line.end().is_err() || (action.is_none() && edits.is_empty()) {
        if line.take("set") {
            edits.push(packet_edit(line)?);
            continue;
        }
        let word = line.text("an action")?;
        let one = match word.as_str() {
            "drop" => TcamAction::Drop,
            "count" => TcamAction::Count,
            "requeue" => TcamAction::SetQueue(line.whole("a queue", 0, 7)?),
            "redirect" => {
                let port = line.name("target port after `redirect`")?;
                TcamAction::Forward {
                    port: port_of(port, line, ports)?,
                    queue: None,
                    vlan: None,
                }
            }
            other => {
                let known = "count, drop, redirect, requeue, set";
                return Err(line.unknown("rule action", other, known));
            }
        };
        if action.replace(one).is_some() {
            return Err(line.error("a rule has one action, next to what it `set`s"));
        }
    }
    Ok((action.unwrap_or_default(), edits))
}

/// What follows `set`: the field and its new value.
fn packet_edit(line: &mut Line) -> Result<PacketEdit, String> {
    let field = line.text("a field after `set`")?;
    let mac = |line: &mut Line| {
        let text = line.text("a MAC address")?;
        crate::check::parse_mac(&text)
            .ok_or_else(|| line.error(format!("`{text}` is not a MAC address")))
    };
    let ip = |line: &mut Line| {
        let text = line.text("an IP address")?;
        let ip = text.parse().map(Ip);
        ip.map_err(|_| line.error(format!("`{text}` is not an IP address")))
    };
    Ok(match field.as_str() {
        "vlan" => PacketEdit::Vlan(line.vlan()?),
        "pcp" => PacketEdit::Pcp(line.whole("pcp", 0, 7)?),
        "untagged" => PacketEdit::Untag,
        "dscp" => PacketEdit::Dscp(line.whole("dscp", 0, 63)?),
        "dst_mac" => PacketEdit::DstMac(mac(line)?),
        "src_mac" => PacketEdit::SrcMac(mac(line)?),
        "dst_ip" => PacketEdit::DstIp(ip(line)?),
        "src_ip" => PacketEdit::SrcIp(ip(line)?),
        "dst_port" => PacketEdit::DstPort(line.whole("dst_port", 0, u16::MAX)?),
        "src_port" => PacketEdit::SrcPort(line.whole("src_port", 0, u16::MAX)?),
        other => {
            let known =
                "vlan, pcp, untagged, dscp, dst_mac, src_mac, dst_ip, src_ip, dst_port, src_port";
            return Err(line.unknown("field", other, known));
        }
    })
}

/// The offset and the bytes that say `vlan`, `pcp` and gPTP, and which of their bits count. gPTP
/// without a VLAN or priority is untagged. Without any, one byte of which no bit counts: it takes
/// every frame.
fn tag_match(vlan: Option<u16>, pcp: Option<u8>, gptp: bool) -> (u16, Vec<u8>, Vec<u8>) {
    const GPTP: [u8; 2] = [0x88, 0xf7];
    if vlan.is_none() && pcp.is_none() {
        return match gptp {
            true => (TAG.1, GPTP.to_vec(), vec![0xff; 2]),
            false => (0, vec![0], vec![0]),
        };
    }
    let pack = |pcp: u16, vlan: u16| (pcp << 13 | vlan).to_be_bytes();
    let value = pack(pcp.unwrap_or(0).into(), vlan.unwrap_or(0));
    let mask = pack(pcp.map_or(0, |_| 7), vlan.map_or(0, |_| 0x0fff));
    let mut value = [TAG.0, value].concat();
    let mut mask = [[0xff, 0xff], mask].concat();
    if gptp {
        value.extend(GPTP);
        mask.extend([0xff; 2]);
    }
    (TAG.1, value, mask)
}
