//! Capture: the frames on chosen ports, byte for byte, as pcapng.

use super::*;

/// Packet capture at selected ports (see [`NetSim::capture_ports`]).
pub(super) struct CaptureRt {
    pub(super) selected: Vec<bool>,
    pub(super) sink: Box<dyn CaptureSink>,
    pub(super) records: u64,
    pub(super) error: Option<std::io::Error>,
    /// Records not yet written, earliest first. An ingress record is stamped at the frame's
    /// start but made when its last bit arrives, so records are held for `horizon_ns` (the
    /// longest frame time of any port) and written in timestamp order.
    pub(super) pending: std::collections::BinaryHeap<std::cmp::Reverse<PendingRecord>>,
    pub(super) seq: u64,
    pub(super) horizon_ns: u64,
}

pub(super) struct PendingRecord {
    pub(super) t: u64,
    pub(super) seq: u64,
    pub(super) rec: CaptureRecord,
    pub(super) times: crate::capture::CaptureTimes,
}

impl PartialEq for PendingRecord {
    fn eq(&self, o: &Self) -> bool {
        (self.t, self.seq) == (o.t, o.seq)
    }
}

impl Eq for PendingRecord {}

impl PartialOrd for PendingRecord {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}

impl Ord for PendingRecord {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        (self.t, self.seq).cmp(&(o.t, o.seq))
    }
}

impl CaptureRt {
    /// Write every held record stamped before `before` (all of them for `u64::MAX`).
    pub(super) fn release(&mut self, before: u64) {
        while let Some(std::cmp::Reverse(p)) = self.pending.peek() {
            if p.t >= before || self.error.is_some() {
                break;
            }
            let std::cmp::Reverse(p) = self.pending.pop().unwrap();
            match self.sink.record_with_times(&p.rec, p.times) {
                Ok(()) => self.records += 1,
                Err(e) => self.error = Some(e),
            }
        }
    }
}

/// Ports to capture and where the records go (see [`NetSim::capture_ports`]).
pub struct CaptureRequest {
    /// Capture-path globs (`<system>.<node>.<port>`); empty = every port.
    pub ports: Vec<String>,
    pub sink: Box<dyn CaptureSink>,
}

/// What a capture recorded.
#[derive(Debug, Clone, Serialize)]
pub struct CaptureResult {
    /// Capture paths of the selected ports.
    pub ports: Vec<String>,
    pub records: u64,
}

/// [`simulate_to`], also capturing full frames at the requested ports.
pub fn simulate_with_capture(
    spec: NetSpec,
    out: Option<(&std::path::Path, crate::columnar::RunFormat)>,
    capture: Option<CaptureRequest>,
) -> Result<(RunSummary, Observer, Option<CaptureResult>), String> {
    let mut sim = NetSim::new(spec)?;
    if let Some((dir, fmt)) = out {
        sim.obs
            .stream_to(dir, fmt)
            .map_err(|e| format!("failed to create run directory '{}': {e}", dir.display()))?;
    }
    let ports = capture.map(|c| sim.capture_ports(&c.ports, c.sink));
    if matches!(&ports, Some(p) if p.is_empty()) {
        let all = sim.capture_paths();
        let shown: Vec<&str> = all.iter().take(4).map(String::as_str).collect();
        return Err(format!(
            "no port matches the capture globs (ports are named like {}{})",
            shown.join(", "),
            if all.len() > 4 { ", ..." } else { "" }
        ));
    }
    let summary = sim.run();
    let result = match ports {
        None => None,
        Some(ports) => {
            let records = sim
                .finish_capture()
                .map_err(|e| format!("packet capture failed: {e}"))?;
            Some(CaptureResult { ports, records })
        }
    };
    Ok((summary, sim.obs, result))
}

/// The browser module has no clock of its own.
fn host_utc_ns() -> Option<u64> {
    if cfg!(target_arch = "wasm32") {
        return None;
    }
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    u64::try_from(since.ok()?.as_nanos()).ok()
}

impl NetSim {
    /// Capture path of a port: `<system>.<node>.<port>`, what capture globs match.
    fn port_capture_path(&self, port: usize) -> String {
        let p = &self.ports[port];
        format!("{}.{}", self.nodes[p.node].path, p.name)
    }

    /// Capture paths of every port, in model order.
    pub fn capture_paths(&self) -> Vec<String> {
        (0..self.ports.len())
            .map(|i| self.port_capture_path(i))
            .collect()
    }

    /// Record the frames of every port whose capture path matches one of `globs` (`*` and `?`;
    /// an empty list selects every port) into `sink`, both directions, with full wire bytes
    /// ([`crate::wire`]). Egress is stamped when the destination MAC starts leaving the port,
    /// ingress when it starts arriving; a frame lost to a bit error is seen leaving, not
    /// arriving. Returns the selected capture paths. Call before [`NetSim::run`].
    pub fn capture_ports(&mut self, globs: &[String], sink: Box<dyn CaptureSink>) -> Vec<String> {
        let paths = self.capture_paths();
        let selected: Vec<bool> = paths
            .iter()
            .map(|p| globs.is_empty() || globs.iter().any(|g| crate::observe::glob_match(g, p)))
            .collect();
        // Longest frame time of any port: the largest frame (MTU + headers) at the slowest link.
        let max_frame = self.streams.iter().map(|s| s.mtu).max().unwrap_or(1500) as f64 + 64.0;
        let horizon_ns = self
            .ports
            .iter()
            .map(|p| ((max_frame + 8.0) * 8.0 * 1e9 / p.speed_bps).ceil() as u64 + p.phy_rx_ns + 1)
            .max()
            .unwrap_or(0);
        let chosen = paths
            .into_iter()
            .zip(&selected)
            .filter(|(_, s)| **s)
            .map(|(p, _)| p)
            .collect();
        self.capture = Some(CaptureRt {
            selected,
            sink,
            records: 0,
            error: None,
            pending: Default::default(),
            seq: 0,
            horizon_ns,
        });
        chosen
    }

    /// End the capture: the number of records written, or the first write error.
    pub fn finish_capture(&mut self) -> std::io::Result<u64> {
        match self.capture.take() {
            None => Ok(0),
            Some(mut c) => {
                c.release(u64::MAX);
                match c.error.take() {
                    Some(e) => Err(e),
                    None => c.sink.flush().map(|_| c.records),
                }
            }
        }
    }

    pub(super) fn capture_frame(
        &mut self,
        now: u64,
        t: u64,
        port: usize,
        frame: &Frame,
        dir: Direction,
    ) {
        match &self.capture {
            Some(c) if c.selected[port] && c.error.is_none() => {}
            _ => return,
        }
        let bytes = self.frame_bytes(frame);
        let len = bytes.len() as u32;
        let rec = CaptureRecord {
            time: SimTimeNs(t),
            port: self.port_capture_path(port),
            direction: dir,
            packet: PacketBytes::new(bytes, len, PacketProvenance::Synthetic)
                .expect("stored length equals frame length"),
        };
        let times = self.capture_times(port, t);
        let c = self.capture.as_mut().unwrap();
        c.seq += 1;
        c.pending.push(std::cmp::Reverse(PendingRecord {
            t,
            seq: c.seq,
            rec,
            times,
        }));
        // Records made from now on are stamped no earlier than now - horizon.
        let before = now.saturating_sub(c.horizon_ns);
        c.release(before);
    }

    /// What the port's clock shows at true time `t`, and the computer's now if the sink asks.
    fn capture_times(&self, port: usize, t: u64) -> crate::capture::CaptureTimes {
        let port_rt = &self.ports[port];
        let node = &self.nodes[port_rt.node];
        let uses_port_clock =
            |&(_, g): &(usize, &domains::NodeDomain)| g.member && g.clk == port_rt.clock;
        let port_tai = node
            .domains
            .iter()
            .enumerate()
            .filter(uses_port_clock)
            .min_by_key(|(d, _)| *d != node.app_domain)
            .and_then(|(d, g)| {
                let spec = self.spec.domain(d);
                let ns = spec.ptp_epoch_s as i128 * 1_000_000_000 + g.clock.read(t).round() as i128;
                Some((spec.profile.domain_number, u64::try_from(ns).ok()?))
            });
        let wanted = |c: &CaptureRt| c.sink.wants_host_time();
        let host_utc_ns = match self.capture.as_ref().is_some_and(wanted) {
            true => host_utc_ns(),
            false => None,
        };
        crate::capture::CaptureTimes {
            port_tai,
            host_utc_ns,
        }
    }

    /// Wire bytes of a frame (destination MAC to the end of the payload, no FCS).
    pub(super) fn frame_bytes(&self, frame: &Frame) -> Vec<u8> {
        let b = if let Some(p) = &frame.pkt {
            p.bytes()
        } else {
            match frame.payload {
                Payload::Data {
                    stream,
                    frame: k,
                    dgram,
                    frag,
                    ..
                } => self.data_bytes(frame, stream as usize, k, dgram, frag as usize),
                Payload::Ptp { msg, from, to } => {
                    self.build_ptp_bytes(frame.route, to.dom(), msg, from as usize, to.node())
                }
                Payload::External { .. } | Payload::Group(_) => Vec::new(),
            }
        };
        wire::pad_to(b, (frame.bytes as usize).saturating_sub(4))
    }

    fn data_bytes(&self, f: &Frame, si: usize, k: u32, dgram: u32, frag: usize) -> Vec<u8> {
        match &f.pkt {
            Some(p) => p.bytes(),
            None => self.data_packet(f, si, k, dgram, frag, 0).bytes(),
        }
    }

    /// The packet of fragment `frag` of datagram `dgram` of frame `k` of stream `si`.
    fn data_packet(
        &self,
        f: &Frame,
        si: usize,
        k: u32,
        dgram: u32,
        frag: usize,
        depth: usize,
    ) -> Packet {
        let payload = self.streams[si]
            .groups
            .iter()
            .flat_map(|g| g.1.iter())
            .nth(dgram as usize)
            .copied()
            .unwrap_or(0);
        let (d, eth) = self.datagram(si, k, dgram, payload, f.mcast, f.pcp);
        let wire_len = (f.bytes as usize).saturating_sub(4);
        Packet::data(eth, &d, self.streams[si].mtu, frag, wire_len, depth)
    }

    /// Datagram `dgram` (of `payload` bytes) of frame `k` of stream `si`, and its Ethernet
    /// addressing: what every fragment of it carries.
    pub(super) fn datagram(
        &self,
        si: usize,
        k: u32,
        dgram: u32,
        payload: u32,
        mcast: u16,
        pcp: u8,
    ) -> (wire::Datagram, EthAddr) {
        let s = &self.streams[si];
        // The talker stamps with its own UTC clock: the local time it released the datagram's
        // group on (its schedule, so every copy of the datagram carries the same bytes) on the
        // PTP timescale, minus the TAI-UTC offset.
        let group = s.dgram_group.get(dgram as usize).copied().unwrap_or(0) as usize;
        let local = s.phase_local_ns
            + k as f64 * s.period_local_ns
            + s.groups.get(group).map_or(0.0, |g| g.0);
        let release_ns = self.utc_release_ns(s.talker, local);
        let (from, to) = self.stream_ports(s);
        let t = &self.spec.streams[s.spec_ix].traffic;
        let ipv6 = matches!(s.ip, IpVersion::Ipv6);
        let d = wire::Datagram {
            stream: si as u32,
            frame: k,
            dgram,
            count: k as u64 * s.dgram_count as u64 + dgram as u64 + 1,
            release_ns,
            payload,
            udp_destination_port: self.spec.streams[s.spec_ix]
                .udp_multicast_v4
                .map(|socket| socket.1),
            ipv6,
            src_ip4: check::port_ipv4_of(&self.spec, s.talker, from),
            src_ip6: check::port_ipv6_of(&self.spec, s.talker, from),
            dst_mac: check::mac_of(&self.spec, s.listener, to),
            dst_ip4: check::port_ipv4_of(&self.spec, s.listener, to),
            dst_ip6: check::port_ipv6_of(&self.spec, s.listener, to),
            dscp: t.dscp,
        };
        let d = match mcast {
            0 => d,
            g => {
                let m = &self.multicast.groups[g as usize - 1];
                wire::Datagram {
                    dst_mac: m.mac,
                    dst_ip4: m.ip4,
                    dst_ip6: m.ip6,
                    ..d
                }
            }
        };
        // The VID is the stream's explicit VID, else the talker port's first VLAN.
        let vid = t
            .vid
            .or_else(|| self.spec.nodes[s.talker].ports[from].vlans.first().copied());
        let tag =
            (t.vlan_tagged || t.vid.is_some()).then_some((pcp, vid.unwrap_or(wire::DATA_VID)));
        let eth = EthAddr {
            dst: d.dst_mac,
            src: check::mac_of(&self.spec, s.talker, from),
            tag,
        };
        (d, eth)
    }

    /// Local time `local_ns` of the domain `talker` uses, as UTC.
    pub(super) fn utc_release_ns(&self, talker: usize, local_ns: f64) -> u64 {
        let g = self.spec.domain(self.nodes[talker].app_domain);
        ((g.ptp_epoch_s as i128 - g.current_utc_offset_s as i128) * 1_000_000_000
            + local_ns.floor() as i128)
            .max(0) as u64
    }

    /// The talker's and the listener's port (local indices) at the ends of a stream's route.
    fn stream_ports(&self, s: &StreamRt) -> (usize, usize) {
        let route = &self.routes[s.route as usize];
        let end = route.last().and_then(|p| self.ports[*p as usize].peer);
        (
            route.first().map_or(0, |p| self.local_port(*p as usize)),
            end.map_or(0, |p| self.local_port(p)),
        )
    }

    /// Local index of a global port at its node.
    pub(super) fn local_port(&self, port: usize) -> usize {
        port - self.nodes[self.ports[port].node].port_base
    }

    pub(super) fn build_ptp_bytes(
        &self,
        route: u32,
        dom: usize,
        msg: Ptp,
        from: usize,
        to: usize,
    ) -> Vec<u8> {
        let route = &self.routes[route as usize];
        let out = route[0] as usize;
        let src_port = self.local_port(out);
        let source = (
            check::clock_identity(&self.spec, from, src_port),
            src_port as u16 + 1,
        );
        let g = self.spec.domain(dom);
        let p = &g.profile;
        let interval = match msg {
            Ptp::PdelayReq { .. } => p.log_pdelay_req_interval,
            _ => p.log_sync_interval,
        };
        let h = wire::PtpHeader {
            // With several domains the link delay is common to all: 802.1AS-2020 sends Pdelay
            // with domainNumber 0.
            domain: self.ptp_wire_domain(dom, msg),
            source,
            sequence_id: msg.seq() as u16,
            log_interval: interval as i8,
            epoch_s: g.ptp_epoch_s,
        };
        let tag = self.spec.nodes[from].ports[src_port]
            .gptp_vlan
            .map(|vid| (p.ptp_pcp, vid));
        let mut b = wire::eth_header(
            wire::GPTP_MAC,
            check::mac_of(&self.spec, from, src_port),
            tag,
            wire::ETH_PTP,
        );
        b.extend(wire::ptp_message(&self.ptp_body(route, dom, msg, to), &h));
        b
    }

    /// The part of a gPTP message that depends on its type.
    fn ptp_body(&self, route: &[u32], dom: usize, msg: Ptp, to: usize) -> wire::PtpMsg {
        let requester = || {
            let last = *route.last().unwrap() as usize;
            let at = self.ports[last].peer.unwrap_or(last);
            debug_assert_eq!(self.ports[at].node, to);
            (
                check::clock_identity(&self.spec, to, self.local_port(at)),
                self.local_port(at) as u16 + 1,
            )
        };
        match msg {
            Ptp::Sync { .. } => wire::PtpMsg::Sync,
            Ptp::FollowUp { seq, v } => {
                let [origin, corr, rr] = self.gptp.in_flight.get(v);
                wire::PtpMsg::FollowUp {
                    origin_ns: origin,
                    correction_ns: corr,
                    rate_ratio: rr,
                    time_base: self.gptp.domains[dom].time_base(seq),
                }
            }
            Ptp::PdelayReq { .. } => wire::PtpMsg::PdelayReq,
            Ptp::PdelayResp { v, .. } => wire::PtpMsg::PdelayResp {
                t2_ns: self.gptp.in_flight.get(v)[0],
                requester: requester(),
            },
            Ptp::PdelayRespFu { v, .. } => wire::PtpMsg::PdelayRespFu {
                t3_ns: self.gptp.in_flight.get(v)[0],
                requester: requester(),
            },
        }
    }
}
