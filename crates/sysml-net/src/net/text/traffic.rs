//! What a network text says of the traffic: streams, cameras, pipelines, services, requirements.

use super::*;

/// `stream name a.p -> b.q vlan 100 pcp 5 { ... }`, after its first word.
///
/// Without `bytes` and `period`, a frame of 1400 B every 10 ms; both are then in the SysML.
pub(super) fn stream(
    s: &Statement,
    mut line: Line,
    net: &mut Network,
    later: &mut Later,
) -> Result<(), String> {
    let name = later.new_name(&mut line, "stream name")?;
    line.take(":");
    let from = later.end(&mut line)?;
    line.expect("->")?;
    let to = later.end(&mut line)?;
    let mut packets = Packetization {
        vid: Some(1),
        udp_payload_b: Bytes(1400.0),
        ..Packetization::default()
    };
    let mut release = Release {
        period_s: Some(Seconds(0.01)),
        pattern: TxPattern::Paced,
        ..Release::default()
    };
    while let Some(word) = line.word().map(str::to_string) {
        match word.as_str() {
            "vlan" => packets.vid = Some(line.vlan()?),
            "pcp" => packets.pcp = line.whole("pcp", 0, 7)?,
            _ => return Err(line.unknown("word", &word, "vlan, pcp")),
        }
    }
    let ends = [from, to].map(|(node, port)| format!("{node}.{port}"));
    let stream = net.stream(&name, &ends[0], &ends[1]);
    stream.bytes_per_frame = Some(Bytes(1400.0));
    for s in s.body() {
        s.no_body()?;
        let mut line = s.read();
        directive(&mut line, stream, &mut release, &mut packets)?;
        line.end()?;
    }
    stream.release = Some(release);
    stream.packetization = Some(packets);
    Ok(())
}

fn directive(
    line: &mut Line,
    stream: &mut Stream,
    release: &mut Release,
    packets: &mut Packetization,
) -> Result<(), String> {
    let word = line.word().unwrap_or_default().to_string();
    match word.as_str() {
        "bytes" => stream.bytes_per_frame = Some(Bytes(line.positive("bytes")?)),
        "udp_payload" => packets.udp_payload_b = Bytes(line.positive("udp_payload")?),
        "period" => {
            let period = line.time("period")?;
            if period.0 <= 0.0 {
                return Err(line.error("period must be above 0"));
            }
            release.period_s = Some(period);
        }
        "phase" => release.phase_s = line.span("phase")?,
        "deadline" => stream.deadline_s = Some(line.span("deadline")?),
        "active_fraction" => release.active_fraction = line.ratio("active_fraction")?,
        "lines" => release.lines_per_frame = line.whole("lines", 1, u32::MAX)?,
        "group" => stream.group = Some(line.text("the group's name")?),
        "group_mac" => stream.group_mac = Some(group_mac(line)?),
        "broadcast" => stream.broadcast = true,
        "join_at" => stream.join_at_s = Some(line.span("join_at")?),
        "leave_at" => stream.leave_at_s = Some(line.span("leave_at")?),
        "udp_multicast" => stream.udp_multicast_v4 = Some(udp_multicast(line)?),
        "ip" => {
            let versions = [("v4", IpVersion::Ipv4), ("v6", IpVersion::Ipv6)];
            packets.ip_version = line.choice("ip", &versions)?;
        }
        "pattern" => {
            let patterns = [
                ("paced", TxPattern::Paced),
                ("per_line_burst", TxPattern::PerLineBurst),
                ("perLineBurst", TxPattern::PerLineBurst),
                ("single_burst", TxPattern::SingleBurst),
                ("singleBurst", TxPattern::SingleBurst),
            ];
            release.pattern = line.choice("pattern", &patterns)?;
        }
        _ => {
            let known = "bytes, period, phase, deadline, udp_payload, active_fraction, lines, \
                         pattern, group, group_mac, broadcast, udp_multicast, join_at, leave_at, ip";
            return Err(line.unknown("stream directive", &word, known));
        }
    }
    Ok(())
}

/// `group_mac "01:00:5e:00:00:07"`
fn group_mac(line: &mut Line) -> Result<[u8; 6], String> {
    let text = line.text("a MAC address in quotes")?;
    let mac = crate::check::parse_mac(&text).filter(|m| m[0] & 1 != 0 && *m != [0xff; 6]);
    mac.ok_or_else(|| line.error(format!("`{text}` is not the MAC address of a group")))
}

/// `udp_multicast "239.0.0.7" 5000`
fn udp_multicast(line: &mut Line) -> Result<([u8; 4], u16), String> {
    let text = line.text("an IP address in quotes")?;
    let ip = text.parse::<std::net::Ipv4Addr>().ok();
    let ip = ip.filter(std::net::Ipv4Addr::is_multicast);
    let ip = ip.ok_or_else(|| line.error(format!("`{text}` is not an IPv4 multicast address")))?;
    Ok((ip.octets(), line.whole("a UDP port", 1, u16::MAX)?))
}

/// `req ID: sync_accuracy max_offset 1 us settle 1 s`, or
/// `req ID: stream_deadline stream max_loss 0.01`
pub(super) fn requirement(
    line: &mut Line,
    net: &mut Network,
    later: &mut Later,
) -> Result<(), String> {
    let id = later.new_name(line, "requirement id")?;
    line.take(":");
    let kind = line.text("requirement kind")?;
    if kind == "sync_accuracy" {
        let (mut max_offset_s, mut settle_time_s) = (us(1.0), ms(500.0));
        let mut by = net.gptp.name.clone();
        while let Some(word) = line.word().map(str::to_string) {
            match word.as_str() {
                "max_offset" => max_offset_s = line.span("max_offset")?,
                "settle" => settle_time_s = line.span("settle")?,
                "domain" => by = line.name("the name of a sync_domain")?,
                _ => return Err(line.unknown("word", &word, "max_offset, settle, domain")),
            }
        }
        if !net.domains().any(|d| d.name == by) {
            return Err(line.error(format!("there is no sync_domain `{by}` above")));
        }
        let kind = RequirementKind::SyncAccuracy {
            max_offset_s,
            settle_time_s,
        };
        net.satisfy(&id, &by, kind);
    } else if kind == "stream_deadline" {
        let stream = line.name("stream name")?;
        later.streams.push((line.line, stream.clone()));
        let max_loss_ratio = match line.take("max_loss") {
            true => line.ratio("max_loss")?,
            false => 0.0,
        };
        net.satisfy(
            &id,
            &stream,
            RequirementKind::StreamDeadline { max_loss_ratio },
        );
    } else {
        let known = "sync_accuracy, stream_deadline";
        return Err(line.unknown("requirement kind", &kind, known));
    }
    Ok(())
}

/// `mipi name from camera to ecu.csi0 fps 30 bytes 2073600 transfer 12 ms fifo 4`: a camera's
/// frames, over the time `transfer` each, into a buffer of `fifo` frames.
pub(super) fn mipi(line: &mut Line, net: &mut Network, later: &mut Later) -> Result<(), String> {
    let name = later.new_name(line, "mipi name")?;
    let (mut camera, mut to) = (None, None);
    let (mut fps, mut bytes) = (30.0, 2_073_600.0);
    let (mut transfer, mut fifo) = (None, None);
    while let Some(word) = line.word().map(str::to_string) {
        match word.as_str() {
            "from" => camera = Some(later.node(line)?),
            "to" => to = Some(line.end_point()?),
            "fps" => fps = line.positive("fps")?,
            "bytes" => bytes = line.positive("bytes")?,
            "transfer" => transfer = Some(line.span("transfer")?.0),
            "fifo" => fifo = Some(line.whole("fifo", 1u32, 1024)?),
            _ => return Err(line.unknown("word", &word, "from, to, fps, bytes, transfer, fifo")),
        }
    }
    let camera = camera.ok_or_else(|| line.error("a mipi channel needs `from` a camera"))?;
    let (ecu, port) = to.ok_or_else(|| line.error("a mipi channel needs `to ecu.input`"))?;
    later.ends.push((line.line, ecu.clone(), None));
    let active_fraction = transfer.map_or(0.8, |t| t * fps);
    if !(active_fraction > 0.0 && active_fraction <= 1.0) {
        return Err(line.error(format!(
            "transfer must fit in a frame's time, {} s",
            1.0 / fps
        )));
    }
    net.mipi_channel(MipiChannelSpec {
        name,
        camera,
        ecu,
        port,
        virtual_channel: 0,
        lanes: 1,
        // Just fast enough for `transfer`.
        lane_rate_bps: BitsPerSecond(bytes * 8.0 * fps / active_fraction),
        frame_rate_hz: Hertz(fps),
        phase_s: Seconds(0.0),
        active_fraction,
        bytes_per_frame: Bytes(bytes),
        rx_fifo_bytes: fifo.map(|frames| Bytes(bytes * f64::from(frames))),
        sync: FrameSync::FreeRunning,
        drift_ppm: None,
    });
    Ok(())
}

/// `pipeline name on ecu in input emit a, b proc 3 ms inflight 4`: each frame of `input`, a
/// stream or a camera, is worked on and then sent as the streams `a` and `b`.
pub(super) fn pipeline(
    line: &mut Line,
    net: &mut Network,
    later: &mut Later,
) -> Result<(), String> {
    let name = later.new_name(line, "pipeline name")?;
    let (mut ecu, mut input) = (None, None);
    let (mut emits, mut processing_delay) = (Vec::new(), Dist::default());
    let mut max_in_flight = None;
    while let Some(word) = line.word().map(str::to_string) {
        match word.as_str() {
            "on" => ecu = Some(later.node(line)?),
            "in" => {
                input = Some(line.name("a stream or mipi channel")?);
                if line.take(",") {
                    return Err(line.error("one input starts a pipeline; write one per input"));
                }
            }
            "emit" => {
                emits = line.names("a stream")?;
                let streams = emits.iter().map(|s| (line.line, s.clone()));
                later.streams.extend(streams);
            }
            "proc" => processing_delay.mean = line.span("proc")?,
            "inflight" => max_in_flight = Some(line.whole("inflight", 1, u32::MAX)?),
            _ => return Err(line.unknown("word", &word, "on, in, emit, proc, inflight")),
        }
    }
    let ecu = ecu.ok_or_else(|| line.error("a pipeline needs `on` a node"))?;
    let input = input.ok_or_else(|| line.error("a pipeline needs `in` an input"))?;
    later.triggers.push((line.line, input));
    net.pipeline(PipelineSpec {
        name,
        ecu,
        // Which kind of input it is, `start_pipelines` finds out.
        trigger: PipelineTrigger::EthStream {
            stream: String::new(),
        },
        processing_delay,
        decimation: 1,
        max_in_flight,
        emits,
    });
    Ok(())
}

/// The input of each pipeline, when all streams and channels are known.
pub(super) fn start_pipelines(
    net: &mut Network,
    triggers: &[(usize, String)],
) -> Result<(), String> {
    for (pipeline, (line, input)) in net.pipelines.iter_mut().zip(triggers) {
        pipeline.trigger = if net.mipi_channels.iter().any(|c| c.name == *input) {
            PipelineTrigger::MipiChannel {
                channel: input.clone(),
            }
        } else if net.streams.iter().any(|s| s.name == *input) {
            PipelineTrigger::EthStream {
                stream: input.clone(),
            }
        } else {
            return Err(format!(
                "line {line}: there is no stream or mipi channel `{input}`"
            ));
        };
    }
    Ok(())
}

/// `service name id 101 provider server subs a, b offer_at 10 ms`: a SOME/IP service that `a`
/// and `b` find during the run.
pub(super) fn service(line: &mut Line, net: &mut Network, later: &mut Later) -> Result<(), String> {
    let name = later.new_name(line, "service name")?;
    let (mut server, mut id) = (None, 1);
    let (mut subscribers, mut ready_time_s) = (Vec::new(), Seconds(0.0));
    while let Some(word) = line.word().map(str::to_string) {
        match word.as_str() {
            "id" => id = line.whole("id", 1, 0xfffe)?,
            "provider" => server = Some(later.node(line)?),
            "subs" => {
                subscribers = line.names("a node")?;
                let nodes = subscribers.iter().map(|n| (line.line, n.clone(), None));
                later.ends.extend(nodes);
            }
            "offer_at" => ready_time_s = line.span("offer_at")?,
            _ => return Err(line.unknown("word", &word, "id, provider, subs, offer_at")),
        }
    }
    let server = server.ok_or_else(|| line.error("a service needs a `provider`"))?;
    later.subscribers.push((line.line, subscribers));
    let service = net.service(&name, &server, &[]);
    service.service_id = id;
    service.ready_time_s = ready_time_s;
    Ok(())
}

/// The events of each service: the streams from its provider to its subscribers, or to anyone
/// when none are named.
pub(super) fn find_events(
    net: &mut Network,
    subscribers: &[(usize, Vec<String>)],
) -> Result<(), String> {
    let node = |end: &str| end.split('.').next().unwrap_or_default().to_string();
    for (service, (line, subs)) in net.services.iter_mut().zip(subscribers) {
        let sent = net
            .streams
            .iter()
            .filter(|s| node(&s.talker) == service.server);
        let wanted = |s: &&Stream| subs.is_empty() || subs.contains(&node(&s.listener));
        let events: Vec<&Stream> = sent.filter(wanted).collect();
        let without = |sub: &&String| !events.iter().any(|s| node(&s.listener) == **sub);
        if let Some(sub) = subs.iter().find(without) {
            let (name, server) = (&service.name, &service.server);
            return Err(format!(
                "line {line}: `{sub}` subscribes to `{name}`, but no stream goes from \
                 `{server}` to it"
            ));
        }
        if events.is_empty() {
            let server = &service.server;
            return Err(format!(
                "line {line}: no stream from `{server}` for its events"
            ));
        }
        service.events = events.iter().map(|s| s.name.clone()).collect();
    }
    Ok(())
}
