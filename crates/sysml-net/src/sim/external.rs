//! The boundary to the outside: frames that come in from, and go out to, something that is not simulated.

use super::*;

/// Delivered external full-size packet handed to the callback registered via
/// [`NetSim::set_external_rx_handler`].
#[derive(Debug, Clone)]
pub struct ExternalDelivery {
    pub time_ns: u64,
    pub node: String,
    pub port: String,
    pub id: u64,
    pub packet: Arc<Packet>,
}

/// Outbound gPTP frame captured from a peer toward a port whose gPTP is channeled externally.
#[derive(Debug, Clone)]
pub struct ExternalPtpFrame {
    pub time_ns: u64,
    pub node: String,
    pub port: String,
    pub domain: usize,
    pub bytes: Vec<u8>,
}

impl NetSim {
    /// Inject an external full-size Ethernet [`Packet`] into `(node, port)` at simulation time
    /// `at_ns`. Copies share the packet's underlying buffer until modified. Returns the assigned ID.
    pub fn inject_external(
        &mut self,
        at_ns: u64,
        node: &str,
        port: &str,
        packet: Arc<Packet>,
        pcp: u8,
    ) -> Result<u64, String> {
        if packet.wire_len() < 14 {
            return Err(format!(
                "external packet length {} B is shorter than 14-byte Ethernet header",
                packet.wire_len()
            ));
        }
        let ni = self
            .spec
            .node_index(node)
            .ok_or_else(|| format!("unknown node `{node}`"))?;
        let local = self.spec.nodes[ni]
            .ports
            .iter()
            .position(|p| p.name == port)
            .ok_or_else(|| format!("node `{node}` has no port `{port}`"))?;
        let global = self.nodes[ni].port_base + local;
        let bytes = u32::try_from(packet.wire_len() + 4)
            .map_err(|_| "external packet length exceeds u32".to_string())?;
        let id = self.next_external_id;
        self.next_external_id += 1;
        let frame = Frame {
            ingress_port: None,
            bytes,
            shared_slot: 0,
            pkt: Some(packet),
            pcp: pcp.min(7),
            queue_override: None,
            switch_hops: self.nodes[ni].bridge.as_ref().map(|_| MAX_SWITCH_HOPS),
            switch_path: None,
            mirrored: false,
            route: 0,
            hop: 0,
            mcast: 0,
            payload: Payload::External { id },
        };
        if let Some(q) = self.queue.as_mut() {
            q.schedule(
                SimTimeNs(at_ns.max(self.now_ns)),
                Ev::Enqueue {
                    port: global as u32,
                    frame,
                },
            );
        } else {
            self.pending_external.push((at_ns, global, frame));
        }
        Ok(id)
    }

    /// Register a callback invoked whenever an external packet is delivered to an end station.
    pub fn set_external_rx_handler(&mut self, handler: Box<dyn FnMut(ExternalDelivery)>) {
        self.external_rx = Some(handler);
    }

    fn resolve_port_global(&self, node: &str, port: &str) -> Result<(usize, usize), String> {
        let ni = self
            .spec
            .node_index(node)
            .ok_or_else(|| format!("unknown node `{node}`"))?;
        let local = self.spec.nodes[ni]
            .ports
            .iter()
            .position(|p| p.name == port)
            .ok_or_else(|| format!("node `{node}` has no port `{port}`"))?;
        Ok((ni, self.nodes[ni].port_base + local))
    }

    /// Enable or disable external TX replacement and gPTP channeling on `(node, port)`.
    pub fn set_port_external_mode(
        &mut self,
        node: &str,
        port: &str,
        replace_tx: bool,
        ptp_channel: bool,
    ) -> Result<(), String> {
        let (_, global) = self.resolve_port_global(node, port)?;
        self.ports[global].external_replace_tx = replace_tx;
        self.ports[global].external_ptp_channel = ptp_channel;
        Ok(())
    }

    /// Read `(replace_tx, ptp_channel)` configured on `(node, port)`.
    pub fn port_external_mode(&self, node: &str, port: &str) -> Result<(bool, bool), String> {
        let (_, global) = self.resolve_port_global(node, port)?;
        let p = &self.ports[global];
        Ok((p.external_replace_tx, p.external_ptp_channel))
    }

    /// Register a callback invoked when a peer sends a gPTP frame to a channeled external port.
    pub fn set_external_ptp_tx_handler(&mut self, handler: Box<dyn FnMut(ExternalPtpFrame)>) {
        self.external_ptp_tx = Some(handler);
    }

    /// Remove any registered external gPTP TX callback.
    pub fn clear_external_ptp_tx_handler(&mut self) {
        self.external_ptp_tx = None;
    }

    /// Inject an external Ethernet gPTP frame (`0x88f7`) into `(node, port)` at simulation time
    /// `at_ns`. Parses the IEEE 802.1AS message and enters the peer link using the port's gPTP
    /// route (or direct link peer route if none is precomputed). Returns the assigned external ID.
    pub fn inject_external_ptp(
        &mut self,
        at_ns: u64,
        node: &str,
        port: &str,
        raw_eth_frame: Vec<u8>,
    ) -> Result<u64, String> {
        let (ni, global) = self.resolve_port_global(node, port)?;
        let peer_port = self.ports[global]
            .peer
            .ok_or_else(|| format!("port `{node}.{port}` is not linked"))?;
        let (tag, ptp_bytes) = wire::parse_eth_ptp_payload(&raw_eth_frame)
            .ok_or_else(|| "external gPTP frame is not EtherType 0x88f7".to_string())?;
        if ptp_bytes.len() < 34 {
            return Err(format!(
                "external gPTP payload too short ({} bytes)",
                ptp_bytes.len()
            ));
        }
        let mtype = ptp_bytes[0] & 0x0f;
        let dom_num = ptp_bytes[4];
        let is_pdelay = matches!(mtype, 0x2 | 0x3 | 0xa);
        let dom = (0..self.domains.len())
            .find(|&d| self.spec.domain(d).profile.domain_number == dom_num)
            .or_else(|| {
                (is_pdelay && dom_num == 0).then(|| {
                    self.nodes[ni]
                        .pdelay
                        .iter()
                        .find(|pd| pd.port == global)
                        .map_or(0, |pd| pd.domain)
                })
            })
            .ok_or_else(|| format!("no gPTP domain matches domainNumber {dom_num}"))?;
        let epoch_s = self.spec.domain(dom).ptp_epoch_s;
        let (ptp_msg, header) = wire::parse_ptp_message(ptp_bytes, epoch_s)?;
        let (peer_node, route) =
            if let Some(pd) = self.nodes[ni].pdelay.iter().find(|pd| pd.port == global) {
                (pd.peer, pd.r_out)
            } else if let Some(down) = self.nodes[ni].domains[dom]
                .downstream
                .iter()
                .find(|d| self.routes[d.route as usize].first() == Some(&(global as u32)))
            {
                (down.peer, down.route)
            } else {
                let pnode = self.ports[peer_port].node;
                let route = if let Some(ix) = self
                    .routes
                    .iter()
                    .position(|r| r.len() == 1 && r[0] == global as u32)
                {
                    ix as u32
                } else {
                    let ix = self.routes.len() as u32;
                    self.routes.push(vec![global as u32]);
                    ix
                };
                (pnode, route)
            };
        let seq = header.sequence_id as u32;
        let msg = match ptp_msg {
            wire::PtpMsg::Sync => Ptp::Sync { seq },
            wire::PtpMsg::FollowUp {
                origin_ns,
                correction_ns,
                rate_ratio,
                ..
            } => Ptp::FollowUp {
                seq,
                v: self.ptp_val([origin_ns, correction_ns, rate_ratio]),
            },
            wire::PtpMsg::PdelayReq => Ptp::PdelayReq { seq },
            wire::PtpMsg::PdelayResp { t2_ns, .. } => Ptp::PdelayResp {
                seq,
                v: self.ptp_val([t2_ns, 0.0, 0.0]),
            },
            wire::PtpMsg::PdelayRespFu { t3_ns, .. } => Ptp::PdelayRespFu {
                seq,
                v: self.ptp_val([t3_ns, 0.0, 0.0]),
            },
        };
        let bytes = (raw_eth_frame.len().max(60) + 4) as u32;
        let pkt = Arc::new(Packet::whole(wire::pad_to(
            raw_eth_frame,
            (bytes - 4) as usize,
        )));
        let pcp = tag
            .map_or(self.spec.domain(dom).profile.ptp_pcp, |(p, _)| p)
            .min(7);
        let id = self.next_external_id;
        self.next_external_id += 1;
        let frame = Frame {
            ingress_port: None,
            bytes,
            shared_slot: 0,
            pkt: Some(pkt),
            pcp,
            queue_override: None,
            switch_hops: None,
            switch_path: None,
            mirrored: false,
            route,
            hop: 0,
            mcast: 0,
            payload: Payload::Ptp {
                msg,
                from: ni as u32,
                to: PtpTo::new(peer_node, dom),
            },
        };
        if let Some(q) = self.queue.as_mut() {
            q.schedule(
                SimTimeNs(at_ns.max(self.now_ns)),
                Ev::Enqueue {
                    port: global as u32,
                    frame,
                },
            );
        } else {
            self.pending_external.push((at_ns, global, frame));
        }
        Ok(id)
    }

    fn port_mac_of(&self, node: usize, port: usize) -> [u8; 6] {
        self.spec.nodes[node].ports[port]
            .mac
            .unwrap_or_else(|| wire::port_mac(node, port))
    }

    fn shortest_first_hop(&self, start: usize, target: usize, ingress: usize) -> Option<usize> {
        let mut q = VecDeque::new();
        let mut seen = vec![false; self.nodes.len()];
        seen[start] = true;
        let base = self.nodes[start].port_base;
        for p in base..self.ports.len() {
            if self.ports[p].node != start {
                break;
            }
            if p == ingress {
                continue;
            }
            let Some(peer) = self.ports[p].peer else {
                continue;
            };
            let next = self.ports[peer].node;
            if next == target {
                return Some(p);
            }
            if self.nodes[next].bridge.is_some() && !seen[next] {
                seen[next] = true;
                q.push_back((next, p));
            }
        }
        while let Some((u, first_hop)) = q.pop_front() {
            let ubase = self.nodes[u].port_base;
            for p in ubase..self.ports.len() {
                if self.ports[p].node != u {
                    break;
                }
                let Some(peer) = self.ports[p].peer else {
                    continue;
                };
                let next = self.ports[peer].node;
                if next == target {
                    return Some(first_hop);
                }
                if self.nodes[next].bridge.is_some() && !seen[next] {
                    seen[next] = true;
                    q.push_back((next, first_hop));
                }
            }
        }
        None
    }

    pub(super) fn forward_external_without_l2(
        &mut self,
        now: u64,
        node: usize,
        port: usize,
        mut frame: Frame,
        q: &mut EventQueue<Ev>,
    ) {
        if self.spec.nodes[node]
            .bridge
            .as_ref()
            .is_some_and(|b| b.tcam_only)
        {
            self.switch_discard(now, port, &frame, Note::L2ForwardingDrop);
            return;
        }
        if frame.switch_hops == Some(0) {
            self.switch_discard(now, port, &frame, Note::L2ForwardingDrop);
            return;
        }
        frame.switch_hops = Some(frame.switch_hops.unwrap_or(MAX_SWITCH_HOPS) - 1);
        let Some(dst) = frame.pkt.as_deref().map(Packet::dst_mac) else {
            self.switch_discard(now, port, &frame, Note::L2ForwardingDrop);
            return;
        };
        let target = self.spec.nodes.iter().enumerate().find_map(|(ni, ns)| {
            (0..ns.ports.len())
                .any(|pi| self.port_mac_of(ni, pi) == dst)
                .then_some(ni)
        });
        if let Some(target) = target {
            if target != node {
                if let Some(next_port) = self.shortest_first_hop(node, target, port) {
                    self.bridge_egress(now, next_port, frame, q);
                    return;
                }
            }
            self.switch_discard(now, port, &frame, Note::L2ForwardingDrop);
            return;
        }
        if dst[0] & 1 == 1 {
            let base = self.nodes[node].port_base;
            let out: Vec<usize> = (base..self.ports.len())
                .take_while(|&p| self.ports[p].node == node)
                .filter(|&p| p != port && self.ports[p].peer.is_some())
                .collect();
            match out.as_slice() {
                [] => {
                    self.switch_discard(now, port, &frame, Note::L2ForwardingDrop);
                }
                [only] => self.bridge_egress(now, *only, frame, q),
                many => {
                    let slot = self.alloc_shared_slot(node, frame.bytes, many.len());
                    frame.shared_slot = slot;
                    for &egress in many {
                        self.bridge_egress(now, egress, frame.clone(), q);
                    }
                }
            }
        } else {
            self.switch_discard(now, port, &frame, Note::L2ForwardingDrop);
        }
    }
}
