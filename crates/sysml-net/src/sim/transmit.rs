//! From a talker to the wire: release, queues, shapers and transmission.

use super::*;

/// Switch shared-buffer slot backing a replicated multicast/mirror packet.
pub(super) struct SharedSlot {
    pub(super) bytes: u64,
    pub(super) pending_enqueues: u16,
    pub(super) live_ports: u16,
    pub(super) charged: bool,
}

impl NetSim {
    pub(super) fn alloc_shared_slot(&mut self, node: usize, bytes: u32, copies: usize) -> u32 {
        let n = &mut self.nodes[node];
        let slot = SharedSlot {
            bytes: charged_bytes(bytes, n.shared_cell_size_b),
            pending_enqueues: u16::try_from(copies).expect("fanout exceeds u16"),
            live_ports: 0,
            charged: false,
        };
        let idx = if let Some(free) = n.free_shared_slots.pop() {
            n.shared_slots[free as usize] = slot;
            free
        } else {
            let i = n.shared_slots.len() as u32;
            n.shared_slots.push(slot);
            i
        };
        idx + 1
    }

    pub(super) fn abandon_shared_enqueue(&mut self, node: usize, slot_id: u32) {
        if slot_id == 0 {
            return;
        }
        let idx = (slot_id - 1) as usize;
        let n = &mut self.nodes[node];
        let s = &mut n.shared_slots[idx];
        s.pending_enqueues = s.pending_enqueues.saturating_sub(1);
        if s.pending_enqueues == 0 && s.live_ports == 0 {
            debug_assert!(!s.charged);
            n.free_shared_slots.push(idx as u32);
        }
    }

    pub(super) fn release_shared_tx(
        &mut self,
        now: u64,
        node: usize,
        slot_id: u32,
        unshared_bytes: u64,
    ) {
        let n = &mut self.nodes[node];
        if slot_id == 0 {
            n.shared_used = n.shared_used.saturating_sub(unshared_bytes);
            if let Some(id) = n.id_shared {
                let v = n.shared_used as f64;
                self.obs.set(now, id, v);
            }
            return;
        }
        let idx = (slot_id - 1) as usize;
        let s = &mut n.shared_slots[idx];
        s.live_ports = s.live_ports.saturating_sub(1);
        let mut changed = false;
        if s.live_ports == 0 && s.charged {
            s.charged = false;
            n.shared_used = n.shared_used.saturating_sub(s.bytes);
            changed = true;
        }
        if s.live_ports == 0 && s.pending_enqueues == 0 {
            n.free_shared_slots.push(idx as u32);
        }
        if changed {
            if let Some(id) = n.id_shared {
                let v = n.shared_used as f64;
                self.obs.set(now, id, v);
            }
        }
    }

    fn stream_muted(&self, si: usize) -> bool {
        let s = &self.streams[si];
        match s.mcast {
            Some((gi, _)) => self.mcast[gi as usize]
                .first_ports
                .iter()
                .all(|&p| self.ports[p as usize].external_replace_tx),
            None => self.ports[self.routes[s.route as usize][0] as usize].external_replace_tx,
        }
    }

    /// Start tracking frame `k` of stream `si` (released now).
    fn track_frame_with_origin(&mut self, now: u64, si: usize, k: u32, origin_ns: Option<u64>) {
        let counted = now >= self.obs.stats_from_ns;
        let s = &mut self.streams[si];
        s.released += 1;
        if counted {
            s.released_counted += 1;
        }
        s.frames.insert(
            k,
            FrameTrack {
                release_t: now,
                origin_ns,
                remaining: s.dgram_count,
                group_release: GroupRelease::new(s.groups.len()),
                max_dgram_lat: 0,
            },
        );
        let (id, v) = (s.id_released, s.released as f64);
        self.obs.set(now, id, v);
    }

    pub(super) fn release_stream_once(
        &mut self,
        now: u64,
        si: usize,
        origin_ns: u64,
        q: &mut EventQueue<Ev>,
    ) {
        if self.stream_muted(si) {
            return;
        }
        let k = self.streams[si].next_k;
        self.streams[si].next_k += 1;
        for m in self.members(si) {
            self.track_frame_with_origin(now, m, k, Some(origin_ns));
        }
        let s = &self.streams[si];
        let clock = self.nodes[s.talker].app().clock.clone();
        let base = clock.read(now);
        let scale = s.load_multiplier.map_or(1.0, |load| load.recip());
        for (g, (off, _)) in s.groups.iter().enumerate() {
            let t = if *off == 0.0 {
                now
            } else {
                clock.true_at(base + off * scale).max(now)
            };
            q.schedule(
                SimTimeNs(t),
                Ev::GroupRelease {
                    stream: si as u32,
                    k,
                    group: g as u32,
                    release_t: now,
                },
            );
        }
    }

    pub(super) fn on_frame_release(&mut self, now: u64, si: u32, k: u32, q: &mut EventQueue<Ev>) {
        let muted = self.stream_muted(si as usize);
        if !muted {
            for m in self.members(si as usize) {
                self.track_frame_with_origin(now, m, k, None);
            }
        }
        let s = &self.streams[si as usize];
        let clock = self.nodes[s.talker].app().clock.clone();
        let (base, scale) = if let Some(load) = s.load_multiplier {
            (clock.read(now), load.recip())
        } else {
            (s.phase_local_ns + k as f64 * s.period_local_ns, 1.0)
        };
        if !muted {
            for (g, (off, _)) in s.groups.iter().enumerate() {
                let t = if *off == 0.0 {
                    now
                } else {
                    clock.true_at(base + off * scale).max(now)
                };
                q.schedule(
                    SimTimeNs(t),
                    Ev::GroupRelease {
                        stream: si,
                        k,
                        group: g as u32,
                        release_t: now,
                    },
                );
            }
        }
        let next = clock.true_at(base + s.period_local_ns * scale).max(now + 1);
        q.schedule(
            SimTimeNs(next),
            Ev::FrameRelease {
                stream: si,
                k: k + 1,
            },
        );
    }

    pub(super) fn on_group_release(
        &mut self,
        now: u64,
        si: u32,
        k: u32,
        g: u32,
        _release_t: u64,
        q: &mut EventQueue<Ev>,
    ) {
        let s = &self.streams[si as usize];
        let (mcast, mut first_ports) = match s.mcast {
            Some((gi, _)) => (gi + 1, self.mcast[gi as usize].first_ports.clone()),
            None => (0, vec![self.routes[s.route as usize][0]]),
        };
        first_ports.retain(|&p| !self.ports[p as usize].external_replace_tx);
        if first_ports.is_empty() {
            return;
        }
        for m in self.members(si as usize) {
            if let Some(tr) = self.streams[m].frames.get_mut(&k) {
                tr.group_release.set(g as usize, now);
            }
        }
        let s = &self.streams[si as usize];
        let (ip, mtu, vlan, pcp, route) = (s.ip, s.mtu, s.vlan, s.pcp, s.route);
        let dg_base: u32 = s.groups[..g as usize]
            .iter()
            .map(|(_, d)| d.len() as u32)
            .sum();
        let dgrams = s.groups[g as usize].1.clone();
        let release_stamp = (s.load_multiplier.is_some() || s.pipeline_triggered)
            .then(|| self.utc_release_ns(s.talker, self.nodes[s.talker].app().clock.read(now)));
        let tx_delay = {
            let node = &mut self.nodes[s.talker];
            s_to_ns(node.rng.sample(&node.host.tx_processing))
        };
        for (j, payload) in dgrams.into_iter().enumerate() {
            let frags = fragment_sizes(payload, ip, mtu, vlan);
            let nf = frags.len() as u16;
            let dgram = dg_base + j as u32;
            let (mut d, eth) = self.datagram(si as usize, k, dgram, payload, mcast, pcp);
            if let Some(stamp) = release_stamp {
                d.release_ns = stamp;
            }
            // One UDP checksum per datagram, from the fill's cached sums.
            let csum = crate::net::packet::udp_checksum(&d);
            for (fi, bytes) in frags.into_iter().enumerate() {
                let mut frame = Frame {
                    ingress_port: None,
                    queue_override: None,
                    switch_hops: None,
                    switch_path: None,
                    mirrored: false,
                    bytes,
                    shared_slot: 0,
                    pkt: None,
                    pcp,
                    route,
                    hop: 0,
                    mcast,
                    payload: Payload::Data {
                        stream: si,
                        frame: k,
                        dgram: dg_base + j as u32,
                        frag: fi as u16,
                        nfrags: nf,
                    },
                };
                let wire_len = (bytes as usize).saturating_sub(4);
                let pkt = Packet::data_with_checksum(
                    eth.clone(),
                    &d,
                    mtu,
                    fi,
                    wire_len,
                    self.window_depth,
                    csum,
                );
                frame.pkt = Some(Arc::new(pkt));
                if let Some(copies) = &mut self.copies {
                    copies.start(&frame, first_ports.len());
                }
                for &port in &first_ports {
                    let frame = frame.clone();
                    if tx_delay == 0 {
                        self.enqueue(now, port as usize, frame, q);
                    } else {
                        q.schedule(SimTimeNs(now + tx_delay), Ev::Enqueue { port, frame });
                    }
                }
            }
        }
    }

    pub(super) fn enqueue(&mut self, now: u64, port: usize, frame: Frame, q: &mut EventQueue<Ev>) {
        let p = &self.ports[port];
        let qi = frame
            .queue_override
            .unwrap_or(p.pcp_to_queue[frame.pcp as usize & 7]) as usize;
        let node = p.node;
        let slot_id = frame.shared_slot;
        let is_bridge = self.nodes[node].bridge.is_some();
        if p.frame_size_limits
            .is_some_and(|limits| frame.bytes > limits.tx)
        {
            let at = p.loc;
            if is_bridge {
                self.abandon_shared_enqueue(node, slot_id);
            }
            self.log(
                now,
                EventKind::Drop,
                at,
                &frame,
                qi as u8,
                0.0,
                Note::EgressFrameTooLarge,
            );
            self.mark_lost(now, &frame, port);
            return;
        }
        let q_cost = charged_bytes(frame.bytes, p.cell_size_b);
        let over_queue = p.cap_b[qi].is_some_and(|c| p.q_bytes[qi] + q_cost > c)
            || p.max_frames
                .is_some_and(|m| p.queues[qi].len() >= m as usize);
        let (s_cost, over_shared) = if is_bridge {
            let n = &self.nodes[node];
            let s_cost = charged_bytes(frame.bytes, n.shared_cell_size_b);
            let over = if slot_id == 0 {
                n.shared_cap.is_some_and(|c| n.shared_used + s_cost > c)
            } else {
                let s = &n.shared_slots[(slot_id - 1) as usize];
                !s.charged && n.shared_cap.is_some_and(|c| n.shared_used + s.bytes > c)
            };
            (s_cost, over)
        } else {
            (0, false)
        };
        if over_queue || over_shared {
            if is_bridge {
                self.abandon_shared_enqueue(node, slot_id);
            }
            let id = self.ports[port].ids[qi].drops;
            self.obs.add(now, id, 1.0);
            let at = self.ports[port].loc;
            self.log(
                now,
                EventKind::Drop,
                at,
                &frame,
                qi as u8,
                0.0,
                if over_queue {
                    Note::QueueFull
                } else {
                    Note::SharedBufferFull
                },
            );
            self.mark_lost(now, &frame, port);
            return;
        }
        if self.obs.full() {
            let at = self.ports[port].loc;
            self.log(
                now,
                EventKind::Enqueue,
                at,
                &frame,
                qi as u8,
                0.0,
                Note::None,
            );
        }
        if self.count_traffic
            && is_bridge
            && matches!(
                frame.payload,
                Payload::Data { .. } | Payload::External { .. }
            )
        {
            if let Some(ingress) = frame.ingress_port {
                if self.ports[ingress].node == node {
                    let multicast = frame.pkt.as_ref().is_some_and(|p| p.dst_mac()[0] & 1 != 0);
                    let counts = self
                        .forwarding
                        .entry((ingress, port, multicast))
                        .or_default();
                    counts.0 += 1;
                    counts.1 += u64::from(frame.bytes);
                }
            }
        }
        let p = &mut self.ports[port];
        p.queues[qi].push_back(frame);
        p.q_bytes[qi] += q_cost;
        let (occ, cnt, qb, ql) = (
            p.ids[qi].occupancy,
            p.ids[qi].frames,
            p.q_bytes[qi] as f64,
            p.queues[qi].len() as f64,
        );
        self.obs.set(now, occ, qb);
        self.obs.set(now, cnt, ql);
        if is_bridge {
            let n = &mut self.nodes[node];
            let mut changed = false;
            if slot_id == 0 {
                n.shared_used += s_cost;
                changed = true;
            } else {
                let s = &mut n.shared_slots[(slot_id - 1) as usize];
                s.pending_enqueues = s.pending_enqueues.saturating_sub(1);
                s.live_ports += 1;
                if !s.charged {
                    s.charged = true;
                    n.shared_used += s.bytes;
                    changed = true;
                }
            }
            if changed {
                if let Some(id) = n.id_shared {
                    let v = n.shared_used as f64;
                    self.obs.set(now, id, v);
                }
            }
        }
        if !self.ports[port].busy {
            self.start_tx(now, port, q);
        }
        // Count frames that waited in the queue, excluding immediate transmission.
        let p = &mut self.ports[port];
        p.queue_peaks_b[qi] = p.queue_peaks_b[qi].max(p.q_bytes[qi]);
    }

    /// Strict priority; on a shaped NIC a data frame also waits until the bucket holds its bytes.
    fn pick_queue(&mut self, now: u64, port: usize, q: &mut EventQueue<Ev>) -> Option<usize> {
        let p = &mut self.ports[port];
        let Some(sh) = p.shaper.as_mut() else {
            return (0..8).rev().find(|&i| !p.queues[i].is_empty());
        };
        sh.refill(now);
        let mut wait: Option<u64> = None;
        for i in (0..8).rev() {
            let Some(f) = p.queues[i].front() else {
                continue;
            };
            if matches!(f.payload, Payload::Ptp { .. }) {
                return Some(i);
            }
            let need = sh.need(f.bytes);
            if sh.tokens >= need - 1e-6 {
                sh.tokens -= need;
                return Some(i);
            }
            let dt = ((need - sh.tokens) / sh.rate_bps * 1e9).ceil().max(1.0) as u64;
            wait = Some(wait.map_or(dt, |w| w.min(dt)));
        }
        let t = now + wait?;
        if sh.wake.is_none_or(|w| w < now || w > t) {
            sh.wake = Some(t);
            q.schedule(SimTimeNs(t), Ev::ShaperReady { port: port as u32 });
        }
        None
    }

    pub(super) fn start_tx(&mut self, now: u64, port: usize, q: &mut EventQueue<Ev>) {
        let Some(qi) = self.pick_queue(now, port, q) else {
            return;
        };
        let p = &mut self.ports[port];
        let mut frame = p.queues[qi].pop_front().unwrap();
        let q_cost = charged_bytes(frame.bytes, p.cell_size_b);
        p.q_bytes[qi] -= q_cost;
        p.busy = true;
        p.tx_frames += 1;
        p.tx_frames_q[qi] += 1;
        let bit_ns = 1e9 / p.speed_bps;
        let wire_ns = ((frame.bytes as f64 + 20.0) * 8.0 * bit_ns).ceil() as u64;
        let sfd_ns = (8.0 * 8.0 * bit_ns).round() as u64;
        let end_ns = ((frame.bytes as f64 + 8.0) * 8.0 * bit_ns).ceil() as u64;
        p.busy_ns += wire_ns;
        let (occ, cnt, qb, ql, idb) = (
            p.ids[qi].occupancy,
            p.ids[qi].frames,
            p.q_bytes[qi] as f64,
            p.queues[qi].len() as f64,
            p.id_busy,
        );
        let (node, peer, prop, ber) = (p.node, p.peer, p.prop_ns, p.ber);
        // The frame reaches the wire after the PHY; a `phy` timestamp is taken there.
        let (phy_tx, wire_t) = (p.phy_tx_ns, now + sfd_ns + p.phy_tx_ns);
        let ts_t = if p.ts_at_phy { wire_t } else { now + sfd_ns };
        self.obs.set(now, occ, qb);
        self.obs.set(now, cnt, ql);
        self.obs.set(now, idb, 1.0);
        if self.nodes[node].bridge.is_some() {
            let s_cost = charged_bytes(frame.bytes, self.nodes[node].shared_cell_size_b);
            self.ports[port].tx_holding = Some((frame.shared_slot, s_cost));
            frame.shared_slot = 0;
        }
        q.schedule(SimTimeNs(now + wire_ns), Ev::TxDone { port: port as u32 });
        self.capture_frame(now, wire_t, port, &frame, Direction::Egress);

        if self.count_traffic {
            self.count_transmission(node, port, &frame);
        }

        // gPTP egress timestamp (at the SFD) and the follow-up messages it triggers.
        if let Payload::Ptp { msg, from, to } = frame.payload {
            if from as usize == node && msg.is_event() && !self.ports[port].external_ptp_channel {
                let n = &mut self.nodes[node];
                let osc = &n.oscs[self.ports[port].clock];
                let clock = &n.domains[to.dom()].clock;
                let (ts, clk_ts) = capture(osc, clock, ts_t, &mut n.rng);
                let at = self.ports[port].loc;
                self.log(now, EventKind::PtpTx, at, &frame, qi as u8, ts, Note::None);
                let end = PtpEnd {
                    node,
                    port,
                    peer: to.node(),
                    dom: to.dom(),
                };
                if self.nodes[node].mcu.is_some() {
                    self.mcu_timestamp(now, end, msg, (ts, clk_ts), q);
                } else {
                    self.on_ptp_egress(now, end, msg, (ts, clk_ts), q);
                }
            }
        }
        if self.obs.full() {
            let at = self.ports[port].loc;
            self.log(
                now,
                EventKind::Transmit,
                at,
                &frame,
                qi as u8,
                0.0,
                Note::None,
            );
        }

        let Some(peer) = peer else {
            match frame.payload {
                Payload::Data { .. } => {
                    if self.copies.is_some() {
                        self.settle_copy(now, &frame, None);
                    }
                }
                Payload::Ptp { msg, .. } => self.release_ptp_val(msg),
                Payload::External { .. } => self.external_dropped += 1,
            }
            return; // unconnected port: the frame leaves the model
        };
        if ber > 0.0 && self.hit_by_bit_error(now, port, (&frame, qi), ber) {
            return;
        }
        // Wire, then the receiver's PHY: `rx_start` is when the frame starts at its MAC.
        let after = phy_tx + prop + self.ports[peer].phy_rx_ns;
        let end_ns = if self.cuts_through(self.ports[peer].node, &frame) {
            (CUT_THROUGH_WINDOW_B.min(frame.bytes) as f64 * 8.0 * bit_ns).ceil() as u64 + sfd_ns
        } else {
            end_ns
        };
        q.schedule(
            SimTimeNs(now + end_ns + after),
            Ev::Rx {
                port: peer as u32,
                frame,
                rx_start: now + sfd_ns + after,
            },
        );
    }

    /// Whether a bit error destroys the frame on the wire of `port`; it is counted as lost then.
    fn hit_by_bit_error(
        &mut self,
        now: u64,
        port: usize,
        (frame, queue): (&Frame, usize),
        ber: f64,
    ) -> bool {
        let p_err = 1.0 - (1.0 - ber).powf(frame.bytes as f64 * 8.0);
        let node = self.ports[port].node;
        if self.nodes[node].rng.unit() >= p_err {
            return false;
        }
        self.obs.add(now, self.ports[port].id_link_drops, 1.0);
        let at = self.ports[port].loc;
        let why = Note::BitError;
        self.log(now, EventKind::Drop, at, frame, queue as u8, 0.0, why);
        self.mark_lost(now, frame, port);
        true
    }

    /// One frame starts on the wire of `port`: count it, and as timing if it is gPTP.
    fn count_transmission(&mut self, node: usize, port: usize, frame: &Frame) {
        let domain = match frame.payload {
            Payload::Ptp { to, msg, .. } => Some(self.ptp_wire_domain(to.dom(), msg)),
            _ => None,
        };
        let counts = self.wire_activity.entry((port, domain)).or_default();
        counts.0 += 1;
        counts.1 += u64::from(frame.bytes);
        if let Some(domain) = domain {
            let ingress = frame.ingress_port.filter(|&i| self.ports[i].node == node);
            let key = (ingress, Some(port), domain);
            let counts = self.timing_activity.entry(key).or_default();
            counts.0 += 1;
            counts.1 += u64::from(frame.bytes);
        }
    }
}
