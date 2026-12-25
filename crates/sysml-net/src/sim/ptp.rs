//! gPTP: Sync and Follow_Up, peer delay, relays and the servo that steers each clock.

use super::*;

/// The servo states, in the order the run counts them.
pub const SERVO_STATES: [&str; 4] = ["unlocked", "locking", "locked", "holdover"];

pub(super) const UNLOCKED: usize = 0;

pub(super) const LOCKING: usize = 1;

pub(super) const LOCKED: usize = 2;

pub(super) const HOLDOVER: usize = 3;

/// gPTP message sizes (802.1AS PTP message + Ethernet header + FCS; gPTP frames are untagged).
pub(super) const SYNC_B: u32 = 44 + 14 + 4;

pub(super) const FOLLOW_UP_B: u32 = 76 + 14 + 4;

pub(super) const PDELAY_B: u32 = 54 + 14 + 4;

#[derive(Debug, Clone, Copy)]
pub(super) enum Ptp {
    Sync {
        seq: u32,
    },
    /// `v`: (origin, correction, rate ratio) in [`Gptp::in_flight`].
    FollowUp {
        seq: u32,
        v: u32,
    },
    PdelayReq {
        seq: u32,
    },
    /// `v`: t2 in [`Gptp::in_flight`].
    PdelayResp {
        seq: u32,
        v: u32,
    },
    /// `v`: t3 in [`Gptp::in_flight`].
    PdelayRespFu {
        seq: u32,
        v: u32,
    },
}

impl Ptp {
    pub(super) const NAMES: [&'static str; 5] = [
        "Sync",
        "Follow_Up",
        "Pdelay_Req",
        "Pdelay_Resp",
        "Pdelay_Resp_Follow_Up",
    ];

    pub(super) fn idx(&self) -> usize {
        match self {
            Ptp::Sync { .. } => 0,
            Ptp::FollowUp { .. } => 1,
            Ptp::PdelayReq { .. } => 2,
            Ptp::PdelayResp { .. } => 3,
            Ptp::PdelayRespFu { .. } => 4,
        }
    }

    #[allow(dead_code)]
    pub(super) fn name(&self) -> &'static str {
        match self {
            Ptp::Sync { .. } => "Sync",
            Ptp::FollowUp { .. } => "Follow_Up",
            Ptp::PdelayReq { .. } => "Pdelay_Req",
            Ptp::PdelayResp { .. } => "Pdelay_Resp",
            Ptp::PdelayRespFu { .. } => "Pdelay_Resp_Follow_Up",
        }
    }
    pub(super) fn seq(&self) -> u32 {
        match *self {
            Ptp::Sync { seq }
            | Ptp::FollowUp { seq, .. }
            | Ptp::PdelayReq { seq }
            | Ptp::PdelayResp { seq, .. }
            | Ptp::PdelayRespFu { seq, .. } => seq,
        }
    }
    pub(super) fn is_event(&self) -> bool {
        matches!(
            self,
            Ptp::Sync { .. } | Ptp::PdelayReq { .. } | Ptp::PdelayResp { .. }
        )
    }
}

/// Which gPTP link end a message was seen at.
#[derive(Debug, Clone, Copy)]
pub(super) struct PtpEnd {
    pub(super) node: usize,
    /// Global port index.
    pub(super) port: usize,
    pub(super) peer: usize,
    pub(super) dom: usize,
}

/// The receiver of a gPTP message (24 bits) and its domain (8 bits; for Pdelay the one the link
/// end measures for). Packed: every queued event carries a frame, and its size sets the speed
/// of the event queue.
#[derive(Debug, Clone, Copy)]
pub(super) struct PtpTo(u32);

impl PtpTo {
    pub(super) fn new(node: usize, dom: usize) -> Self {
        debug_assert!(node < 1 << 24 && dom < 1 << 8);
        Self((dom as u32) << 24 | node as u32)
    }
    pub(super) fn node(self) -> usize {
        (self.0 & 0xff_ffff) as usize
    }
    pub(super) fn dom(self) -> usize {
        (self.0 >> 24) as usize
    }
}

/// 802.1AS asCapable and neighborRateRatio of a link end in one domain (fixed true with `asCapableStatic`).
pub(super) struct AsCapable {
    pub(super) domain: usize,
    pub(super) on: bool,
    pub(super) nrr: f64,
    pub(super) id: Option<StateId>,
}

impl PdelayRt {
    pub(super) fn capable(&self, dom: usize) -> bool {
        self.as_capable.iter().all(|a| a.domain != dom || a.on)
    }

    pub(super) fn nrr_for(&self, dom: usize) -> f64 {
        self.as_capable
            .iter()
            .find(|a| a.domain == dom)
            .map_or(self.nrr, |a| a.nrr)
    }
}

/// One port's Pdelay initiator (802.1AS MDPdelayReq): every port of every gPTP node measures
/// its link, so each link is measured from both ends.
pub(super) struct PdelayRt {
    /// The domain whose Pdelay settings it uses: the first that uses the link.
    pub(super) domain: usize,
    /// The gPTP neighbour, the route to it and the global index of the first port on that route.
    pub(super) peer: usize,
    pub(super) r_out: u32,
    pub(super) port: usize,
    pub(super) interval_ns: u64,
    pub(super) seq: u32,
    pub(super) outstanding: bool,
    pub(super) t1: Option<f64>,
    pub(super) t2: f64,
    pub(super) t4: Option<f64>,
    pub(super) history: VecDeque<(f64, f64)>,
    pub(super) mld_ns: f64,
    pub(super) nrr: f64,
    pub(super) lost: u64,
    /// Lost responses in a row.
    pub(super) lost_run: u32,
    /// One per domain that uses the link.
    pub(super) as_capable: Vec<AsCapable>,
    pub(super) id_mld: StateId,
    pub(super) id_nrr: StateId,
    pub(super) id_lost: StateId,
}

/// The timestamps that gPTP messages in flight carry. They are kept out of [`Frame`], so that every
/// event stays small, and a place is used again once its message has arrived or is lost.
#[derive(Default)]
pub(super) struct PtpValues {
    values: Vec<[f64; 3]>,
    free: Vec<u32>,
}

impl PtpValues {
    pub(super) fn put(&mut self, v: [f64; 3]) -> u32 {
        if let Some(i) = self.free.pop() {
            self.values[i as usize] = v;
            i
        } else {
            self.values.push(v);
            (self.values.len() - 1) as u32
        }
    }

    pub(super) fn get(&self, v: u32) -> [f64; 3] {
        self.values[v as usize]
    }

    /// The message is gone, and with it the values it carried.
    pub(super) fn release(&mut self, msg: Ptp) {
        match msg {
            Ptp::FollowUp { v, .. } | Ptp::PdelayResp { v, .. } | Ptp::PdelayRespFu { v, .. } => {
                self.free.push(v);
            }
            Ptp::Sync { .. } | Ptp::PdelayReq { .. } => {}
        }
    }

    /// Places made so far, and those of them that are free.
    #[cfg(test)]
    pub(super) fn places(&self) -> (usize, &[u32]) {
        (self.values.len(), &self.free)
    }
}

/// The gPTP domains of the run.
pub(super) struct Gptp {
    pub(super) domains: Vec<domains::DomainRun>,
    /// Clock pairs recorded by nodes in several domains.
    pub(super) cross: Vec<domains::CrossRt>,
    pub(super) in_flight: PtpValues,
}

impl NetSim {
    /// On-wire domain, shared by timing telemetry and the packet encoder.
    pub(super) fn ptp_wire_domain(&self, dom: usize, msg: Ptp) -> u8 {
        let pdelay = !matches!(msg, Ptp::Sync { .. } | Ptp::FollowUp { .. });
        if pdelay && !self.spec.other_domains.is_empty() {
            0
        } else {
            self.spec.domain(dom).profile.domain_number
        }
    }

    /// A gPTP message to its neighbour, carrying its real packet when classification needs it.
    pub(super) fn ptp_frame(
        &self,
        from: usize,
        to: usize,
        dom: usize,
        route: u32,
        msg: Ptp,
    ) -> Frame {
        let raw_len = match msg {
            Ptp::Sync { .. } => SYNC_B,
            Ptp::FollowUp { .. } => FOLLOW_UP_B,
            _ => PDELAY_B,
        };
        let first = self.routes[route as usize][0] as usize;
        let tagged = self.spec.nodes[from].ports[self.local_port(first)]
            .gptp_vlan
            .is_some();
        let bytes = (raw_len + if tagged { 4 } else { 0 }).max(64);
        let pkt = if self.any_tcam || tagged {
            let raw = self.build_ptp_bytes(route, dom, msg, from, to);
            Some(Arc::new(Packet::whole(wire::pad_to(
                raw,
                (bytes - 4) as usize,
            ))))
        } else {
            None
        };
        let pcp = self.spec.domain(dom).profile.ptp_pcp;
        let payload = Payload::Ptp {
            msg,
            from: from as u32,
            to: PtpTo::new(to, dom),
        };
        Frame {
            route,
            ..Frame::new(bytes, pcp, pkt, payload)
        }
    }

    pub(super) fn send_ptp(&mut self, now: u64, frame: Frame, q: &mut EventQueue<Ev>) {
        let first = self.routes[frame.route as usize][0] as usize;
        let node = self.ports[first].node;
        if self.nodes[node].mcu.is_some() {
            return self.mcu_send(now, node, frame, q);
        }
        self.enqueue(now, first, frame, q);
    }

    /// An event message left `at.node` towards `at.peer` with egress timestamps `ts` on the
    /// oscillator and `clk_ts` on the domain's clock.
    pub(super) fn on_ptp_egress(
        &mut self,
        now: u64,
        at: PtpEnd,
        msg: Ptp,
        (ts, clk_ts): (f64, f64),
        q: &mut EventQueue<Ev>,
    ) {
        let PtpEnd { node, dom, .. } = at;
        match msg {
            Ptp::Sync { seq } => {
                let gp = &mut self.nodes[node].domains[dom];
                let (is_gm, clk) = (gp.is_gm, gp.clk);
                let Some(down) = gp.downstream.iter_mut().find(|d| d.peer == at.peer) else {
                    return;
                };
                if is_gm {
                    // The domain's time, and its rate against the oscillator that times the
                    // links: with an external time source these are not the same clock.
                    let r = down.route;
                    let rr = gp.clock.rate() / self.nodes[node].oscs[clk].rate();
                    let fu = Ptp::FollowUp {
                        seq,
                        v: self.gptp.in_flight.put([clk_ts, 0.0, rr]),
                    };
                    let frame = self.ptp_frame(node, at.peer, dom, r, fu);
                    self.send_ptp(now, frame, q);
                } else {
                    down.pending = Some((seq, ts));
                    let arrived = gp.sync_in.filter(|s| s.0 == seq);
                    if let Some((_, t_in, _)) = arrived {
                        self.note_residence(node, t_in, ts);
                    }
                    self.try_relay_follow_up(now, node, dom, q);
                }
            }
            Ptp::PdelayReq { seq } => {
                if let Some(pd) = self.pdelay_at(at) {
                    if pd.seq == seq {
                        pd.t1 = Some(ts);
                    }
                }
            }
            Ptp::PdelayResp { seq, .. } => {
                // Two-step responder: t3 goes out in the Resp_Follow_Up.
                if let Some(r) = self.pdelay_at(at).map(|p| p.r_out) {
                    let v = self.gptp.in_flight.put([ts, 0.0, 0.0]);
                    let msg = Ptp::PdelayRespFu { seq, v };
                    let frame = self.ptp_frame(node, at.peer, dom, r, msg);
                    self.send_ptp(now, frame, q);
                }
            }
            _ => {}
        }
    }

    fn try_relay_follow_up(&mut self, now: u64, node: usize, dom: usize, q: &mut EventQueue<Ev>) {
        let gp = &self.nodes[node].domains[dom];
        let (Some((sseq, t_in, _)), Some((fseq, origin, corr, rr))) = (gp.sync_in, gp.fu_in) else {
            return;
        };
        if (sseq as u16) != (fseq as u16) {
            return;
        }
        let (mld, nrr) = self.nodes[node]
            .up_pd(dom)
            .map(|p| (p.mld_ns, p.nrr_for(dom)))
            .unwrap_or((0.0, 1.0));
        let rr_cum = rr * nrr;
        let mut out = Vec::new();
        for down in &mut self.nodes[node].domains[dom].downstream {
            if let Some((seq, t_eg)) = down.pending {
                if (seq as u16) == (fseq as u16) {
                    // 802.1AS 11.2.14.2.1: upstreamTxTime = ingress - neighborPropDelay /
                    // neighborRateRatio (the link delay is measured in the neighbor's time base).
                    let c = corr + rr_cum * (mld / nrr + (t_eg - t_in));
                    out.push((down.peer, down.route, c));
                    down.pending = None;
                }
            }
        }
        for (d, r, c) in out {
            let fu = Ptp::FollowUp {
                seq: fseq,
                v: self.gptp.in_flight.put([origin, c, rr_cum]),
            };
            let frame = self.ptp_frame(node, d, dom, r, fu);
            self.send_ptp(now, frame, q);
        }
    }

    /// Time-aware relay: a Sync to every downstream peer (after the fabric).
    fn relay_sync(&mut self, now: u64, node: usize, dom: usize, seq: u32, q: &mut EventQueue<Ev>) {
        let down = self.nodes[node].domains[dom].downstream.clone();
        if down.is_empty() {
            return;
        }
        let n = &mut self.nodes[node];
        let fabric = n.bridge.as_ref().map(|b| b.fabric_latency);
        let lat = fabric.map_or(0, |d| s_to_ns(n.rng.sample(&d)));
        for d in down {
            if !self.nodes[node].pdelay[d.pd].capable(dom) {
                continue;
            }
            let frame = self.ptp_frame(node, d.peer, dom, d.route, Ptp::Sync { seq });
            if self.nodes[node].mcu.is_some() {
                self.send_ptp(now, frame, q);
                continue;
            }
            let port = self.routes[d.route as usize][0];
            q.schedule(SimTimeNs(now + lat), Ev::Enqueue { port, frame });
        }
    }

    /// A message from `at.peer` arrived at `at.node`; `stamps`: its ingress timestamps on the
    /// oscillator and on the domain's clock.
    pub(super) fn on_ptp_rx(
        &mut self,
        now: u64,
        at: PtpEnd,
        msg: Ptp,
        (ts, clk_ts): (f64, f64),
        q: &mut EventQueue<Ev>,
    ) {
        let PtpEnd { node, dom, .. } = at;
        match msg {
            Ptp::Sync { seq } => {
                if !self.is_from_upstream(at) {
                    return;
                }
                self.nodes[node].domains[dom].sync_in = Some((seq, ts, clk_ts));
                // The software of a managed switch passes it on once the Follow_Up is there.
                if self.nodes[node].mcu.is_none() {
                    self.relay_sync(now, node, dom, seq, q);
                }
            }
            Ptp::FollowUp { seq, v } => {
                let [origin, corr, rr] = self.gptp.in_flight.get(v);
                if !self.is_from_upstream(at) {
                    return;
                }
                self.nodes[node].domains[dom].fu_in = Some((seq, origin, corr, rr));
                if let Some((sseq, _, clk_in)) = self.nodes[node].domains[dom].sync_in {
                    if (sseq as u16) == (seq as u16) {
                        self.servo_update(now, node, dom, clk_in, (origin, corr, rr));
                        if self.nodes[node].mcu.is_some() {
                            self.relay_sync(now, node, dom, sseq, q);
                        }
                    }
                }
                self.try_relay_follow_up(now, node, dom, q);
            }
            Ptp::PdelayReq { seq } => {
                // Responder: reply on the port the request came in on.
                if let Some(r) = self.pdelay_at(at).map(|p| p.r_out) {
                    let v = self.gptp.in_flight.put([ts, 0.0, 0.0]);
                    let msg = Ptp::PdelayResp { seq, v };
                    let frame = self.ptp_frame(node, at.peer, dom, r, msg);
                    self.send_ptp(now, frame, q);
                }
            }
            Ptp::PdelayResp { seq, v } => {
                let t2 = self.gptp.in_flight.get(v)[0];
                if let Some(pd) = self.pdelay_at(at) {
                    if (pd.seq as u16) == (seq as u16) {
                        pd.t2 = t2;
                        pd.t4 = Some(ts);
                    }
                }
            }
            Ptp::PdelayRespFu { seq, v } => {
                let t3 = self.gptp.in_flight.get(v)[0];
                let Some(ix) = self.nodes[node].pd_ix(at.peer, at.port) else {
                    return;
                };
                let pd = &mut self.nodes[node].pdelay[ix];
                let (Some(t1), Some(t4)) = (pd.t1, pd.t4) else {
                    return;
                };
                if (pd.seq as u16) != (seq as u16) {
                    return;
                }
                let max_window = pd
                    .as_capable
                    .iter()
                    .map(|a| {
                        self.spec
                            .domain(a.domain)
                            .profile
                            .neighbor_rate_ratio_window
                    })
                    .max()
                    .unwrap_or(2)
                    .max(2) as usize;
                pd.history.push_back((t3, t4));
                while pd.history.len() > max_window {
                    pd.history.pop_front();
                }
                if pd.history.len() >= 2 {
                    for a in &mut pd.as_capable {
                        let w = self
                            .spec
                            .domain(a.domain)
                            .profile
                            .neighbor_rate_ratio_window
                            .max(2) as usize;
                        let start = pd.history.len().saturating_sub(w);
                        let (a3, a4) = pd.history[start];
                        if t4 > a4 {
                            a.nrr = (t3 - a3) / (t4 - a4);
                        }
                    }
                    pd.nrr = pd
                        .as_capable
                        .iter()
                        .find(|a| a.domain == pd.domain)
                        .map_or(pd.nrr, |a| a.nrr);
                }
                pd.mld_ns = (((t4 - t1) * pd.nrr - (t3 - pd.t2)) / 2.0).max(0.0);
                pd.outstanding = false;
                pd.lost_run = 0;
                let (im, iv, ir, nv) = (pd.id_mld, pd.mld_ns * 1e-9, pd.id_nrr, pd.nrr);
                self.obs.set(now, im, iv);
                self.obs.set(now, ir, nv);
                self.set_as_capable(now, node, ix, |p| iv <= p.neighbor_prop_delay_thresh_s.0);
            }
        }
    }

    /// The link end a Pdelay message went through.
    fn pdelay_at(&mut self, at: PtpEnd) -> Option<&mut PdelayRt> {
        let n = &mut self.nodes[at.node];
        n.pd_ix(at.peer, at.port).map(|i| &mut n.pdelay[i])
    }

    /// Update asCapable of a link end in each domain that uses it: `ok` judges by a domain's
    /// profile. Domains with `asCapableStatic` stay asCapable.
    pub(super) fn set_as_capable(
        &mut self,
        now: u64,
        node: usize,
        ix: usize,
        ok: impl Fn(&GptpProfile) -> bool,
    ) {
        for a in &mut self.nodes[node].pdelay[ix].as_capable {
            let p = &self.spec.domain(a.domain).profile;
            let v = p.as_capable_static || ok(p);
            if a.on != v {
                a.on = v;
                if let Some(id) = a.id {
                    self.obs.set(now, id, v as u8 as f64);
                }
            }
        }
    }

    /// Sync and Follow_Up are only taken from the upstream peer, on an asCapable port.
    pub(super) fn is_from_upstream(&self, at: PtpEnd) -> bool {
        let n = &self.nodes[at.node];
        n.domains[at.dom]
            .upstream
            .is_some_and(|(u, pd)| u == at.peer && n.pdelay[pd].capable(at.dom))
    }

    /// 802.1AS MDPdelayReq: the interval timer runs on the port's LocalClock (the free-running
    /// oscillator), not on the synchronized time, so neighbours' requests drift apart.
    pub(super) fn on_pdelay_timer(
        &mut self,
        now: u64,
        node: usize,
        ix: usize,
        q: &mut EventQueue<Ev>,
    ) {
        let pd = &self.nodes[node].pdelay[ix];
        let (port, interval_ns) = (pd.port, pd.interval_ns);
        if self.ports[port].external_ptp_channel || self.mcu_down(node) {
            let c = &self.nodes[node].oscs[self.ports[port].clock];
            let next = c.true_at(c.read(now) + interval_ns as f64).max(now + 1);
            let (node, ix) = (node as u32, ix as u32);
            q.schedule(SimTimeNs(next), Ev::PdelayTimer { node, ix });
            return;
        }
        let pd = &mut self.nodes[node].pdelay[ix];
        let (u, r_up, port, interval_ns, dom) =
            (pd.peer, pd.r_out, pd.port, pd.interval_ns, pd.domain);
        if pd.outstanding {
            pd.lost += 1;
            pd.lost_run += 1;
            let (id, v) = (pd.id_lost, pd.lost as f64);
            self.obs.set(now, id, v);
            // A response in time is what turns asCapable on again.
            let run = pd.lost_run;
            for a in &mut pd.as_capable {
                let p = &self.spec.domain(a.domain).profile;
                if a.on && !p.as_capable_static && run > p.allowed_lost_responses {
                    a.on = false;
                    if let Some(id) = a.id {
                        self.obs.set(now, id, 0.0);
                    }
                }
            }
        }
        let pd = &mut self.nodes[node].pdelay[ix];
        pd.seq = pd.seq.wrapping_add(1);
        pd.outstanding = true;
        pd.t1 = None;
        pd.t4 = None;
        let seq = pd.seq;
        let frame = self.ptp_frame(node, u, dom, r_up, Ptp::PdelayReq { seq });
        self.send_ptp(now, frame, q);
        let c = &self.nodes[node].oscs[self.ports[port].clock];
        let next = c.true_at(c.read(now) + interval_ns as f64).max(now + 1);
        let (node, ix) = (node as u32, ix as u32);
        q.schedule(SimTimeNs(next), Ev::PdelayTimer { node, ix });
    }

    /// Steer a node's clock in domain `dom`. `clk_in`: that clock's timestamp of the Sync ingress;
    /// then the Follow_Up's origin, correction and rate ratio.
    fn servo_update(
        &mut self,
        now: u64,
        node: usize,
        dom: usize,
        clk_in: f64,
        (origin, corr, rr): (f64, f64, f64),
    ) {
        let (mld, nrr) = self.nodes[node]
            .up_pd(dom)
            .map(|p| (p.mld_ns, p.nrr_for(dom)))
            .unwrap_or((0.0, 1.0));
        let rr_cum = rr * nrr;
        let gm_at_rx = origin + corr + rr_cum * mld;
        let offset_ns = clk_in - gm_at_rx;
        let true_off =
            (self.nodes[node].domains[dom].clock.read(now) - self.gm_time(dom, now)) * 1e-9;
        let n = &mut self.nodes[node].domains[dom];
        n.rr_cum = rr_cum;
        n.syncs += 1;
        let interval_s = n
            .servo
            .last_sync_t
            .map(|t| (now - t) as f64 * 1e-9)
            .unwrap_or(0.0);
        let sp = n.servo.spec.clone();
        let mut state = n.servo.state;
        if offset_ns.abs() * 1e-9 > sp.step_threshold_s.0 || state == UNLOCKED {
            // Step the clock; take the frequency from the rate ratio.
            n.clock.step(now, -offset_ns);
            let adj = ((rr_cum - 1.0) * 1e6).clamp(-sp.freq_clamp_ppm, sp.freq_clamp_ppm);
            n.servo.integral_ppm = adj;
            n.clock.set_adj(now, adj);
            state = LOCKING;
            n.servo.consecutive_in_lock = 0;
        } else {
            if interval_s > 0.0 {
                let implied_ppm = offset_ns * 1e-9 / interval_s * 1e6;
                let step =
                    (-sp.ki * implied_ppm).clamp(-sp.max_freq_step_ppm, sp.max_freq_step_ppm);
                n.servo.integral_ppm =
                    (n.servo.integral_ppm + step).clamp(-sp.freq_clamp_ppm, sp.freq_clamp_ppm);
                let adj = n.servo.integral_ppm;
                n.clock.set_adj(now, adj);
            }
            n.clock.step(now, -sp.kp * offset_ns);
            if offset_ns.abs() * 1e-9 <= sp.lock_threshold_s.0 {
                n.servo.consecutive_in_lock += 1;
                if n.servo.consecutive_in_lock >= sp.lock_count {
                    state = LOCKED;
                }
            } else {
                n.servo.consecutive_in_lock = 0;
                state = LOCKING;
            }
        }
        n.servo.state = state;
        n.servo.last_sync_t = Some(now);
        if let Some(ids) = n.ids {
            for (id, v) in [
                (ids.meas, offset_ns * 1e-9),
                (ids.rr, rr_cum),
                (ids.syncs, n.syncs as f64),
                (ids.state, state as f64),
                (ids.adj, n.clock.adj_ppm),
                (ids.integral, n.servo.integral_ppm),
            ] {
                self.obs.set(now, id, v);
            }
        }
        // True offset just before the correction (the worst instant of this interval).
        self.note_true_offset(now, node, dom, true_off);
    }

    /// One random step of every oscillator that wanders.
    pub(super) fn wander(&mut self, now: u64) {
        let dt = self.time.sample_ns as f64 * 1e-9;
        for (spec, n) in self.spec.nodes.iter().zip(&mut self.nodes) {
            for (k, c) in spec.clocks().enumerate() {
                let w = c.drift_wander_ppm_per_s;
                if w > 0.0 {
                    let dd = w * dt.sqrt() * n.rng.normal();
                    n.add_drift(now, k, dd);
                }
            }
        }
    }
}
