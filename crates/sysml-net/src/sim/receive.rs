//! From the wire to a listener or on through a bridge.

use super::*;

impl NetSim {
    pub(super) fn on_rx(
        &mut self,
        now: u64,
        port: usize,
        mut frame: Frame,
        rx_start: u64,
        q: &mut EventQueue<Ev>,
    ) {
        frame.ingress_port = Some(port);
        if let Some(why) = self.lost_on_arrival(port, rx_start) {
            self.switch_discard(now, port, &frame, why);
            return;
        }
        // At the wire, before this port's PHY.
        let wire_t = rx_start - self.ports[port].phy_rx_ns;
        self.capture_frame(now, wire_t, port, &frame, Direction::Ingress);
        if self.too_large(port, &frame) {
            return self.drop_too_large(now, port, &frame);
        }
        frame.queue_override = None;
        let node = self.ports[port].node;
        if self.nodes[node].mcu.as_ref().is_some_and(|m| !m.forwarding) {
            self.switch_discard(now, port, &frame, Note::SwitchResetting);
            return;
        }
        // IEEE 802.1AS frames are link-local: they skip mirror decoding, VLAN/PVID admission and
        // L2 forwarding, but explicit TCAM rules still inspect, count and drop EtherType 0x88f7.
        // The same for the messages about multicast groups.
        let link_local = frame.payload.is_link_local();
        let (l2, hit) = if link_local {
            let hit = self.classifier_hit(port, &frame, None);
            self.edit_by_rule(node, &mut frame, hit);
            (None, hit)
        } else {
            match self.admit(port, &mut frame) {
                Ok(admitted) => admitted,
                Err(why) => {
                    self.switch_discard(now, port, &frame, why);
                    return;
                }
            }
        };
        if !link_local && frame.mirrored && self.nodes[node].bridge.is_none() {
            let (kind, at) = (EventKind::MirrorReceive, self.ports[port].loc);
            return self.log(now, kind, at, &frame, 0, 0.0, Note::None);
        }
        let decision = self.classify(now, port, &mut frame, hit);
        match (l2, decision) {
            (_, classify::Ingress::Drop) => {}
            (Some(l2), decision) => self.l2_forward(now, port, l2, decision, frame, q),
            (None, classify::Ingress::Forward { port, .. }) => {
                frame.switch_hops = Some(frame.switch_hops.unwrap_or(MAX_SWITCH_HOPS) - 1);
                self.bridge_egress(now, port, frame, q);
            }
            (None, classify::Ingress::Continue) => {
                self.follow_route(now, port, frame, (rx_start, wire_t), q)
            }
            // A rule with a port vector may take a timing frame too. It is link-local, so it
            // still reaches the clock here and not the ports of the vector.
            (None, classify::Ingress::Vector { .. }) if link_local => {
                self.follow_route(now, port, frame, (rx_start, wire_t), q)
            }
            (None, classify::Ingress::Vector { .. }) => unreachable!("validated L2 vector"),
        }
    }

    fn too_large(&self, port: usize, frame: &Frame) -> bool {
        self.ports[port].frame_size_limits.is_some_and(|limits| {
            let tagged = frame.pkt.as_ref().is_some_and(|pkt| pkt.vlan().is_some());
            let limit = if tagged {
                limits.rx_tagged
            } else {
                limits.rx_untagged
            };
            frame.bytes > limit
        })
    }

    fn drop_too_large(&mut self, now: u64, port: usize, frame: &Frame) {
        let at = self.ports[port].loc;
        let why = Note::IngressFrameTooLarge;
        self.count_discard(port);
        self.log(now, EventKind::Drop, at, frame, 0, 0.0, why);
        self.mark_lost(now, frame, self.ports[port].peer.unwrap_or(port));
    }

    /// A data frame at a port: the switch's decoding, queue, VLAN rewrite and admission, and the
    /// TCAM rule it hits. `Err`: why it is dropped.
    fn admit(
        &self,
        port: usize,
        frame: &mut Frame,
    ) -> Result<(Option<l2::L2Ingress>, Option<usize>), Note> {
        let received_bytes = frame.bytes;
        let node = self.ports[port].node;
        let l2 = self.nodes[node].l2.as_ref();
        let envelope_key = match l2 {
            Some(l2) => l2
                .decode_mirror(port, frame)
                .map_err(|()| Note::L2ForwardingDrop)?,
            None => None,
        };
        if envelope_key.is_none() {
            if let (Some(l2), Some(packet)) = (l2, frame.pkt.as_deref()) {
                frame.queue_override = l2.ingress_queue(port, packet);
            }
        }
        let hit = self.classifier_hit(port, frame, envelope_key.as_deref());
        self.edit_by_rule(node, frame, hit);
        let Ok(original) = self.rewrite_ingress_vlan(node, frame, hit) else {
            return Err(Note::TcamForwardingDrop);
        };
        let (Some(l2), Some(packet)) = (l2, frame.pkt.as_deref()) else {
            return Ok((None, hit));
        };
        let vlan = l2.admit(port, packet).ok_or(Note::VlanAdmissionDrop)?;
        let ingress = l2::L2Ingress {
            vlan,
            received_bytes,
            original,
        };
        Ok((Some(ingress), hit))
    }

    /// Without a forwarding decision: on along the route or to the group, or it has arrived.
    /// `times`: the first bit at the MAC and at the wire.
    fn follow_route(
        &mut self,
        now: u64,
        port: usize,
        mut frame: Frame,
        times: (u64, u64),
        q: &mut EventQueue<Ev>,
    ) {
        if frame.mcast != 0 {
            return self.on_mcast_rx(now, port, frame, q);
        }
        if let Payload::Group(msg) = frame.payload {
            return self.on_group_rx(now, port, frame, msg, q);
        }
        let node = self.ports[port].node;
        if matches!(frame.payload, Payload::External { .. }) {
            if self.nodes[node].bridge.is_some() {
                return self.forward_external_without_l2(now, node, port, frame, q);
            }
        } else {
            let route = &self.routes[frame.route as usize];
            if frame.switch_hops.is_none() && (frame.hop as usize) + 1 < route.len() {
                // Forward (bridges only).
                let next = route[frame.hop as usize + 1];
                frame.hop += 1;
                return self.bridge_egress(now, next as usize, frame, q);
            }
        }
        match frame.payload {
            Payload::Ptp { msg, from, to } => {
                debug_assert_eq!(to.node(), node);
                let end = PtpEnd {
                    node,
                    port,
                    peer: from as usize,
                    dom: to.dom(),
                };
                self.receive_ptp(now, end, msg, &frame, times, q);
            }
            Payload::Data { .. } => self.receive_data(now, port, &frame, q),
            Payload::External { id } => self.receive_external(now, port, id, frame, q),
            Payload::Group(_) => unreachable!("handled above"),
        }
    }

    fn receive_ptp(
        &mut self,
        now: u64,
        end: PtpEnd,
        msg: Ptp,
        frame: &Frame,
        (rx_start, wire_t): (u64, u64),
        q: &mut EventQueue<Ev>,
    ) {
        let PtpEnd {
            node, port, dom, ..
        } = end;
        if self.ports[port].external_ptp_channel {
            let bytes = self.frame_bytes(frame);
            if let Some(cb) = self.external.on_ptp.as_mut() {
                cb(ExternalPtpFrame {
                    time_ns: wire_t,
                    node: self.spec.nodes[node].name.clone(),
                    port: self.ports[port].name.clone(),
                    domain: dom,
                    bytes,
                });
            }
            self.gptp.in_flight.release(msg);
            return;
        }
        if self.traffic.is_some() {
            let domain = self.ptp_wire_domain(dom, msg);
            if let Some(t) = &mut self.traffic {
                t.count_timing(Some(port), None, domain, frame.bytes);
            }
        }
        let stamps = if msg.is_event() {
            let ts_t = if self.ports[port].ts_at_phy {
                wire_t
            } else {
                rx_start
            };
            let n = &mut self.nodes[node];
            capture(
                &n.oscs[self.ports[port].clock],
                &n.domains[dom].clock,
                ts_t,
                &mut n.rng,
            )
        } else {
            (0.0, 0.0)
        };
        if self.obs.full() {
            let at = self.nodes[node].loc;
            self.log(now, EventKind::PtpRx, at, frame, 0, stamps.0, Note::None);
        }
        if self.nodes[node].mcu.is_some() {
            return self.mcu_receive(now, end, frame.bytes, (msg, stamps), q);
        }
        self.on_ptp_rx(now, end, msg, stamps, q);
        self.gptp.in_flight.release(msg);
    }

    fn receive_data(&mut self, now: u64, port: usize, frame: &Frame, q: &mut EventQueue<Ev>) {
        let Payload::Data { stream, .. } = frame.payload else {
            return;
        };
        let node = self.ports[port].node;
        let si = stream as usize;
        let local = self.local_port(port);
        let expected_port = self.spec.streams[self.streams[si].spec_ix].listener_port;
        if self.streams[si].listener != node
            || expected_port.is_some_and(|expected| expected != local)
        {
            self.count_unwanted(now, node);
            self.switch_discard(now, port, frame, Note::UnexpectedListener);
        } else if !self.end_station_vlan_admits(node, port, frame) {
            self.count_unwanted(now, node);
            self.switch_discard(now, port, frame, Note::VlanAdmissionDrop);
        } else if self.settle_copy(now, frame, Some(si)) && !self.cpu_receives(now, port, frame, q)
        {
            self.application_gets(now, port, frame.clone(), q);
        }
    }

    /// The station has taken in a frame.
    pub(super) fn application_gets(
        &mut self,
        now: u64,
        port: usize,
        frame: Frame,
        q: &mut EventQueue<Ev>,
    ) {
        match frame.payload {
            Payload::Data {
                stream,
                frame: k,
                dgram,
                nfrags,
                ..
            } => {
                let node = self.ports[port].node;
                self.on_data_rx(now, node, (stream, k, dgram), nfrags, &frame, q);
            }
            Payload::External { id } => self.deliver_external(now, port, id, frame),
            _ => {}
        }
    }

    /// The station has no room for a frame that it has received, or stops working on it.
    pub(super) fn refuse_at_stack(&mut self, now: u64, node: usize, frame: &Frame, why: Note) {
        if let Payload::Data {
            stream,
            frame: k,
            dgram,
            ..
        } = frame.payload
        {
            return self.refuse(now, node, (stream, k, dgram), frame, why);
        }
        self.external.dropped += 1;
        let at = self.nodes[node].loc_stack;
        self.log(now, EventKind::Drop, at, frame, 0, 0.0, why);
    }

    fn receive_external(
        &mut self,
        now: u64,
        port: usize,
        id: u64,
        frame: Frame,
        q: &mut EventQueue<Ev>,
    ) {
        let node = self.ports[port].node;
        if !self.end_station_vlan_admits(node, port, &frame) {
            self.count_unwanted(now, node);
            self.switch_discard(now, port, &frame, Note::VlanAdmissionDrop);
        } else if !self.cpu_receives(now, port, &frame, q) {
            self.deliver_external(now, port, id, frame);
        }
    }

    fn deliver_external(&mut self, now: u64, port: usize, id: u64, frame: Frame) {
        let node = self.ports[port].node;
        if !self.accept_rx_sink(now, node, frame.bytes as f64) {
            return self.refuse_at_stack(now, node, &frame, Note::StorageBufferFull);
        }
        self.external.delivered += 1;
        if self.obs.full() {
            let at = self.nodes[node].loc_stack;
            self.log(now, EventKind::Deliver, at, &frame, 0, 0.0, Note::None);
        }
        if let (Some(cb), Some(packet)) = (self.external.on_delivery.as_mut(), frame.pkt) {
            cb(ExternalDelivery {
                time_ns: now,
                node: self.spec.nodes[node].name.clone(),
                port: self.ports[port].name.clone(),
                id,
                packet,
            });
        }
    }

    pub(super) fn end_station_vlan_admits(&self, node: usize, port: usize, frame: &Frame) -> bool {
        let local = self.local_port(port);
        let vlans = &self.spec.nodes[node].ports[local].vlans;
        frame
            .pkt
            .as_ref()
            .and_then(|pkt| pkt.vlan_id())
            .is_none_or(|vid| vlans.is_empty() || vlans.contains(&vid))
    }

    /// The node forwards this frame once its header is in. Link-local ones always arrive whole.
    pub(super) fn cuts_through(&self, node: usize, frame: &Frame) -> bool {
        let mode = self.nodes[node].bridge.as_ref().map(|b| b.forwarding);
        mode == Some(ForwardingMode::CutThrough) && !frame.payload.is_link_local()
    }

    /// A port faster than the one a frame comes in by would run out of bits, so a cut-through
    /// switch waits for the rest of the frame first. How long after the header that is (ns).
    pub(super) fn held_for_faster_port(&self, out: usize, frame: &Frame) -> u64 {
        if !self.cuts_through(self.ports[out].node, frame) {
            return 0;
        }
        let from = frame.ingress_port.and_then(|p| self.ports[p].peer);
        let Some(rate) = from.map(|p| self.ports[p].speed_bps) else {
            return 0;
        };
        if self.ports[out].speed_bps <= rate {
            return 0;
        }
        let rest = frame.bytes.saturating_sub(CUT_THROUGH_WINDOW_B);
        (rest as f64 * 8.0 * 1e9 / rate).ceil() as u64
    }

    pub(super) fn bridge_egress(
        &mut self,
        now: u64,
        port: usize,
        frame: Frame,
        q: &mut EventQueue<Ev>,
    ) {
        let held = self.held_for_faster_port(port, &frame);
        let n = &mut self.nodes[self.ports[port].node];
        let latency = n
            .bridge
            .as_ref()
            .map_or(0, |b| s_to_ns(n.rng.sample(&b.fabric_latency)));
        self.enqueue_after(now, latency + held, port, frame, q);
    }

    pub(super) fn enqueue_after(
        &mut self,
        now: u64,
        latency: u64,
        port: usize,
        frame: Frame,
        q: &mut EventQueue<Ev>,
    ) {
        if latency == 0 {
            self.enqueue(now, port, frame, q);
        } else {
            let port = port as u32;
            q.schedule(SimTimeNs(now + latency), Ev::Enqueue { port, frame });
        }
    }

    /// Fragment `(stream, frame, datagram)`, one of `nfrags`, reached its listener.
    pub(super) fn on_data_rx(
        &mut self,
        now: u64,
        node: usize,
        key: (u32, u32, u32),
        nfrags: u16,
        frame: &Frame,
        q: &mut EventQueue<Ev>,
    ) {
        if !self.accept_rx_sink(now, node, frame.bytes as f64) {
            if let Some(r) = self.nodes[node].reasm.get_mut(&key) {
                r.dead = true;
            }
            self.refuse(now, node, key, frame, Note::StorageBufferFull);
        } else if nfrags <= 1 || self.reassemble(now, node, key, nfrags, frame, q) {
            self.deliver(now, node, key, frame, q);
        }
    }

    /// No room for `frame` at its listener: the whole video frame is lost.
    fn refuse(&mut self, now: u64, node: usize, key: (u32, u32, u32), frame: &Frame, why: Note) {
        let at = self.nodes[node].loc_stack;
        self.log(now, EventKind::Drop, at, frame, 0, 0.0, why);
        self.lose_frame(now, key.0 as usize, key.1);
    }

    /// Puts a fragment with the others of its datagram. True when they are all there.
    fn reassemble(
        &mut self,
        now: u64,
        node: usize,
        key: (u32, u32, u32),
        nfrags: u16,
        frame: &Frame,
        q: &mut EventQueue<Ev>,
    ) -> bool {
        if !self.streams[key.0 as usize].frames.contains_key(&key.1) {
            return false;
        }
        let n = &mut self.nodes[node];
        let bytes = frame.bytes as u64;
        let fresh = !n.reasm.contains_key(&key);
        if n.reasm_used + bytes > n.host.reassembly_buffer_b.0 as u64 {
            if let Some(r) = n.reasm.get_mut(&key) {
                r.dead = true;
            }
            self.obs.add(now, n.id_reasm_drops, 1.0);
            self.refuse(now, node, key, frame, Note::ReassemblyBufferFull);
            return false;
        }
        let r = n.reasm.entry(key).or_insert(Reasm {
            got: 0,
            n: nfrags,
            bytes: 0,
            dead: false,
        });
        r.got += 1;
        r.bytes += bytes;
        n.reasm_used += bytes;
        let (complete, dead) = (r.got == r.n, r.dead);
        if complete {
            n.reasm_used -= r.bytes;
            n.reasm.remove(&key);
        }
        self.obs.set(now, n.id_reasm, n.reasm_used as f64);
        if fresh && !complete {
            let timeout = SimTimeNs(now + s_to_ns(n.host.reassembly_timeout_s));
            let node = node as u32;
            q.schedule(timeout, Ev::ReasmTimeout { node, key });
        }
        complete && !dead
    }

    /// A whole datagram, to the application after the listener's receive path
    /// (`stack.rxProcessing`), which counts in its latency.
    fn deliver(
        &mut self,
        now: u64,
        node: usize,
        (si, k, d): (u32, u32, u32),
        frame: &Frame,
        q: &mut EventQueue<Ev>,
    ) {
        let n = &mut self.nodes[node];
        let done = now + s_to_ns(n.rng.sample(&n.host.rx_processing));
        let at = n.loc_stack;
        let s = &mut self.streams[si as usize];
        let Some(tr) = s.frames.get_mut(&k) else {
            return;
        };
        let g = tr.plan.group_of(d);
        tr.remaining = tr.remaining.saturating_sub(1);
        let is_last = tr.remaining == 0;
        let released = tr.group_release.get(g).filter(|t| *t != u64::MAX);
        if let Some(released) = released {
            tr.max_dgram_lat = tr.max_dgram_lat.max(done.saturating_sub(released));
        }
        if self.obs.full() {
            self.log(now, EventKind::Deliver, at, frame, 0, 0.0, Note::Datagram);
        }
        if !is_last {
            return;
        }
        let tr = self.streams[si as usize].frames.remove(&k).unwrap();
        self.count_frame(now, done, si as usize, &tr);
        self.note_first_frame(done, si as usize);
        self.note_event(done, si as usize, q);
        if self.obs.full() {
            let (lat, span) = (tr.max_dgram_lat, done - tr.release_t);
            let (kind, note) = (EventKind::FrameDone, Note::FrameDone);
            self.log_timed(now, kind, at, frame, 0, 0.0, note, lat, span);
        }
        let stream = si as usize;
        if !self.pipelines.read_stream(stream) {
            return self.forget_parts(now, stream, k);
        }
        let origin_ns = tr.origin_ns.unwrap_or(tr.release_t);
        let bytes = tr.plan.payload_b;
        if done <= now {
            self.trigger_eth_pipelines(now, (si, k), bytes, origin_ns, q);
        } else {
            let trigger = Ev::PipelineTriggerEth {
                stream: si,
                frame: k,
                bytes,
                origin_ns,
            };
            q.schedule(SimTimeNs(done), trigger);
        }
    }

    /// The last datagram of a frame arrived: its latency, and whether it was late.
    fn count_frame(&mut self, now: u64, done: u64, stream: usize, tr: &FrameTrack) {
        let s = &mut self.streams[stream];
        let lat = tr.max_dgram_lat;
        if tr.release_t >= self.obs.stats_from_ns {
            s.delivered += 1;
            s.latencies_ns.push(lat);
            s.max_latency_ns = s.max_latency_ns.max(Some(lat));
            s.max_span_ns = s.max_span_ns.max(done - tr.release_t);
            if let Some(orig) = tr.origin_ns {
                s.e2e_latencies_ns.push(done.saturating_sub(orig));
            }
            if s.deadline_ns.is_some_and(|dl| lat > dl) {
                s.deadline_misses += 1;
                s.first_bad.get_or_insert((now, s.id_misses));
            }
        }
        self.obs.set(now, s.id_delivered, s.delivered as f64);
        self.obs.set(now, s.id_latency, lat as f64 * 1e-9);
        self.obs.set(now, s.id_misses, s.deadline_misses as f64);
    }

    pub(super) fn on_reasm_timeout(&mut self, now: u64, node: usize, key: (u32, u32, u32)) {
        let n = &mut self.nodes[node];
        if let Some(r) = n.reasm.remove(&key) {
            n.reasm_used -= r.bytes;
            let (id, v, idd) = (n.id_reasm, n.reasm_used as f64, n.id_reasm_drops);
            self.obs.set(now, id, v);
            self.obs.add(now, idd, 1.0);
            self.lose_frame(now, key.0 as usize, key.1);
        }
    }
}
