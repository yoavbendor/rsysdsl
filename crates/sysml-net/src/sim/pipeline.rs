//! Phase 3 & 5: MIPI CSI-2 camera channels, reactive and periodic clock-synced ECU
//! processing pipelines, and end-station RX/storage sink leaky-bucket admission.

use std::collections::HashMap;

use serde::Serialize;

use super::*;

#[derive(Debug, Clone, Serialize)]
pub struct MipiChannelSummary {
    pub name: String,
    pub camera: String,
    pub ecu: String,
    pub port: String,
    pub frames_sent: u64,
    pub frames_received: u64,
    pub fifo_drops: u64,
    pub mean_transfer_s: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PipelineSummary {
    pub name: String,
    pub ecu: String,
    pub triggered: u64,
    pub emitted: u64,
    pub overrun_drops: u64,
    #[serde(default, skip_serializing_if = "super::is_zero_u64")]
    pub stale_ticks: u64,
    pub mean_processing_s: f64,
}

pub(super) struct MipiChannelRt {
    pub(super) name: String,
    pub(super) camera: String,
    pub(super) ecu_name: String,
    pub(super) ecu: usize,
    pub(super) port: String,
    pub(super) fifo_port: usize,
    pub(super) lanes: u8,
    pub(super) lane_rate_bps: f64,
    pub(super) frame_rate_hz: f64,
    pub(super) phase_s: f64,
    pub(super) active_fraction: f64,
    pub(super) bytes_per_frame: f64,
    pub(super) rx_fifo_bytes: Option<f64>,
    pub(super) sync: FrameSync,
    pub(super) drift_ppm: Option<f64>,
    pub(super) frames_sent: u64,
    pub(super) frames_received: u64,
    pub(super) fifo_drops: u64,
    pub(super) total_transfer_ns: u64,
    pub(super) id_received: StateId,
    pub(super) id_fifo_drops: StateId,
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct InputSlot {
    pub(super) latest_origin_ns: Option<u64>,
    pub(super) fresh: bool,
}

#[derive(Debug, Clone)]
pub(super) struct PeriodicRt {
    pub(super) fps: f64,
    pub(super) phase_s: f64,
    pub(super) sync: FrameSync,
    pub(super) require_fresh_input: bool,
}

pub(super) struct PipelineRt {
    pub(super) name: String,
    pub(super) ecu_name: String,
    pub(super) ecu: usize,
    pub(super) processing_delay: Dist,
    pub(super) decimation: u32,
    pub(super) max_in_flight: Option<u32>,
    pub(super) emits: Vec<usize>,
    pub(super) periodic: Option<PeriodicRt>,
    pub(super) input_slots: Vec<InputSlot>,
    pub(super) trigger_count: u64,
    pub(super) triggered: u64,
    pub(super) emitted: u64,
    pub(super) overrun_drops: u64,
    pub(super) stale_ticks: u64,
    pub(super) in_flight: u32,
    pub(super) total_proc_ns: u64,
    pub(super) id_in_flight: StateId,
    pub(super) id_overrun_drops: StateId,
    pub(super) id_stale_ticks: Option<StateId>,
}

impl PipelineRt {
    fn record_input(&mut self, slot: usize, origin_ns: u64) {
        if let Some(s) = self.input_slots.get_mut(slot) {
            s.latest_origin_ns = Some(origin_ns);
            s.fresh = true;
        }
    }
}

pub(super) struct RxSinkRt {
    pub(super) rate_bps: f64,
    pub(super) buffer_b: f64,
    pub(super) queued_b: f64,
    pub(super) last_ns: u64,
    pub(super) drops: u64,
    pub(super) id_drops: StateId,
}

#[derive(Clone, Copy)]
enum TickClock {
    MipiFreeRunning { drift_ppm: Option<f64> },
    Clock { node: usize, dom: Option<usize> },
    TrueTime,
}

fn validate_sync(sys: &str, item: &str, sync: &FrameSync, spec: &NetSpec) -> Result<(), String> {
    match sync {
        FrameSync::FreeRunning => Ok(()),
        FrameSync::DomainClock { domain } | FrameSync::ExternalSync { domain } => {
            if let Some(name) = domain {
                if spec.domain_index(name).is_none() {
                    return Err(format!("{sys}.{item}: unknown sync gPTP domain `{name}`"));
                }
            }
            Ok(())
        }
    }
}

pub(super) fn validate(spec: &NetSpec) -> Result<(), String> {
    let sys = &spec.system;
    for n in &spec.nodes {
        if let Some(rate) = n.host.rx_sink_rate_bps {
            if !(rate >= 0.0 && rate.is_finite()) {
                return Err(format!("{sys}.{}.stack: invalid rx_sink_rate_bps", n.name));
            }
        }
        if let Some(buf) = n.host.rx_sink_buffer_b {
            if !(buf >= 0.0 && buf.is_finite()) {
                return Err(format!("{sys}.{}.stack: invalid rx_sink_buffer_b", n.name));
            }
        }
    }

    let mut ch_map: HashMap<&str, &MipiChannelSpec> = HashMap::new();
    for ch in &spec.mipi_channels {
        if ch.name.is_empty() {
            return Err(format!("{sys}: MIPI channel has an empty name"));
        }
        if ch_map.insert(&ch.name, ch).is_some() {
            return Err(format!("{sys}.{}: duplicate MIPI channel name", ch.name));
        }
        if spec.node_index(&ch.ecu).is_none() {
            return Err(format!(
                "{sys}.{}: MIPI channel ECU `{}` does not exist",
                ch.name, ch.ecu
            ));
        }
        if ch.lanes == 0 {
            return Err(format!("{sys}.{}: MIPI lanes must be > 0", ch.name));
        }
        if !(ch.lane_rate_bps > 0.0 && ch.lane_rate_bps.is_finite()) {
            return Err(format!("{sys}.{}: MIPI lane_rate_bps must be > 0", ch.name));
        }
        if !(ch.frame_rate_hz > 0.0 && ch.frame_rate_hz.is_finite()) {
            return Err(format!("{sys}.{}: MIPI frame_rate_hz must be > 0", ch.name));
        }
        if !(ch.bytes_per_frame > 0.0 && ch.bytes_per_frame.is_finite()) {
            return Err(format!(
                "{sys}.{}: MIPI bytes_per_frame must be > 0",
                ch.name
            ));
        }
        if ch.virtual_channel > 15 {
            return Err(format!(
                "{sys}.{}: MIPI virtual_channel {} exceeds 15",
                ch.name, ch.virtual_channel
            ));
        }
        if !ch.phase_s.is_finite()
            || !(ch.active_fraction >= 0.0
                && ch.active_fraction <= 1.0
                && ch.active_fraction.is_finite())
        {
            return Err(format!(
                "{sys}.{}: invalid MIPI phase_s or active_fraction",
                ch.name
            ));
        }
        if let Some(fifo) = ch.rx_fifo_bytes {
            if !(fifo >= 0.0 && fifo.is_finite()) {
                return Err(format!("{sys}.{}: invalid rx_fifo_bytes", ch.name));
            }
        }
        if let Some(ppm) = ch.drift_ppm {
            if !ppm.is_finite() || 1.0 + ppm * 1e-6 <= 0.0 {
                return Err(format!("{sys}.{}: invalid MIPI drift_ppm {ppm}", ch.name));
            }
        }
        validate_sync(sys, &ch.name, &ch.sync, spec)?;
    }

    let mut pipe_names = std::collections::HashSet::new();
    for p in &spec.pipelines {
        if p.name.is_empty() {
            return Err(format!("{sys}: pipeline has an empty name"));
        }
        if !pipe_names.insert(p.name.as_str()) {
            return Err(format!("{sys}.{}: duplicate pipeline name", p.name));
        }
        let Some(ecu_ix) = spec.node_index(&p.ecu) else {
            return Err(format!(
                "{sys}.{}: pipeline ECU `{}` does not exist",
                p.name, p.ecu
            ));
        };
        if p.decimation < 1 {
            return Err(format!("{sys}.{}: pipeline decimation must be >= 1", p.name));
        }
        match &p.trigger {
            PipelineTrigger::MipiChannel { channel } => {
                let Some(ch) = ch_map.get(channel.as_str()) else {
                    return Err(format!(
                        "{sys}.{}: trigger MIPI channel `{channel}` does not exist",
                        p.name
                    ));
                };
                if ch.ecu != p.ecu {
                    return Err(format!(
                        "{sys}.{}: MIPI channel `{channel}` terminates at `{}`, not `{}`",
                        p.name, ch.ecu, p.ecu
                    ));
                }
            }
            PipelineTrigger::EthStream { stream } => {
                let Some(st) = spec.streams.iter().find(|s| s.name == *stream) else {
                    return Err(format!(
                        "{sys}.{}: trigger EthStream `{stream}` does not exist",
                        p.name
                    ));
                };
                if st.listener != ecu_ix {
                    return Err(format!(
                        "{sys}.{}: EthStream `{stream}` listener is `{}`, not `{}`",
                        p.name, spec.nodes[st.listener].name, p.ecu
                    ));
                }
            }
            PipelineTrigger::Periodic {
                fps,
                phase_s,
                sync,
                inputs,
                require_fresh_input: _,
            } => {
                if !(*fps > 0.0 && fps.is_finite()) {
                    return Err(format!("{sys}.{}: pipeline fps must be > 0", p.name));
                }
                if !(*phase_s >= 0.0 && phase_s.is_finite()) {
                    return Err(format!("{sys}.{}: pipeline phase_s must be >= 0", p.name));
                }
                validate_sync(sys, &p.name, sync, spec)?;
                for inp in inputs {
                    match inp {
                        PipelineInput::MipiChannel { channel } => {
                            let Some(ch) = ch_map.get(channel.as_str()) else {
                                return Err(format!(
                                    "{sys}.{}: input MIPI channel `{channel}` does not exist",
                                    p.name
                                ));
                            };
                            if ch.ecu != p.ecu {
                                return Err(format!(
                                    "{sys}.{}: input MIPI channel `{channel}` terminates at `{}`, not `{}`",
                                    p.name, ch.ecu, p.ecu
                                ));
                            }
                        }
                        PipelineInput::EthStream { stream } => {
                            let Some(st) = spec.streams.iter().find(|s| s.name == *stream) else {
                                return Err(format!(
                                    "{sys}.{}: input EthStream `{stream}` does not exist",
                                    p.name
                                ));
                            };
                            if st.listener != ecu_ix {
                                return Err(format!(
                                    "{sys}.{}: input EthStream `{stream}` listener is `{}`, not `{}`",
                                    p.name, spec.nodes[st.listener].name, p.ecu
                                ));
                            }
                        }
                    }
                }
            }
        }
        for em in &p.emits {
            let Some(st) = spec.streams.iter().find(|s| s.name == *em) else {
                return Err(format!(
                    "{sys}.{}: emitted stream `{em}` does not exist",
                    p.name
                ));
            };
            if st.talker != ecu_ix {
                return Err(format!(
                    "{sys}.{}: emitted stream `{em}` talker is `{}`, not `{}`",
                    p.name, spec.nodes[st.talker].name, p.ecu
                ));
            }
        }
    }
    Ok(())
}

impl NetSim {
    pub(super) fn build_pipelines(&mut self) {
        let sys = self.spec.system.clone();

        // ---- MIPI channels ----
        let mut fifo_map: HashMap<(usize, String), usize> = HashMap::new();
        for ch in &self.spec.mipi_channels {
            let ecu = self.spec.node_index(&ch.ecu).expect("validated ecu");
            let fifo_port = *fifo_map
                .entry((ecu, ch.port.clone()))
                .or_insert_with(|| {
                    let ix = self.mipi_fifo_ports.len();
                    self.mipi_fifo_ports.push(0.0);
                    ix
                });
            let id_received = self
                .obs
                .num(format!("{sys}.mipi[{}].framesReceived", ch.name), "1", 0.0);
            let id_fifo_drops = self
                .obs
                .num(format!("{sys}.mipi[{}].fifoDrops", ch.name), "1", 0.0);
            self.mipi_channels.push(MipiChannelRt {
                name: ch.name.clone(),
                camera: ch.camera.clone(),
                ecu_name: ch.ecu.clone(),
                ecu,
                port: ch.port.clone(),
                fifo_port,
                lanes: ch.lanes,
                lane_rate_bps: ch.lane_rate_bps,
                frame_rate_hz: ch.frame_rate_hz,
                phase_s: ch.phase_s,
                active_fraction: ch.active_fraction.clamp(0.0, 1.0),
                bytes_per_frame: ch.bytes_per_frame,
                rx_fifo_bytes: ch.rx_fifo_bytes,
                sync: ch.sync.clone(),
                drift_ppm: ch.drift_ppm,
                frames_sent: 0,
                frames_received: 0,
                fifo_drops: 0,
                total_transfer_ns: 0,
                id_received,
                id_fifo_drops,
            });
        }
        self.mipi_to_pipelines = vec![Vec::new(); self.mipi_channels.len()];
        self.stream_to_pipelines = vec![Vec::new(); self.streams.len()];
        self.mipi_to_inputs = vec![Vec::new(); self.mipi_channels.len()];
        self.stream_to_inputs = vec![Vec::new(); self.streams.len()];

        // ---- Pipelines ----
        let stream_by_name: HashMap<String, usize> = self
            .streams
            .iter()
            .enumerate()
            .map(|(i, s)| (s.name.clone(), i))
            .collect();
        let mipi_by_name: HashMap<String, usize> = self
            .mipi_channels
            .iter()
            .enumerate()
            .map(|(i, c)| (c.name.clone(), i))
            .collect();

        let pipe_specs = self.spec.pipelines.clone();
        for (pi, p) in pipe_specs.iter().enumerate() {
            let ecu = self.spec.node_index(&p.ecu).expect("validated ecu");
            let mut emits = Vec::new();
            let mut seen_groups = std::collections::HashSet::new();
            for em in &p.emits {
                let Some(&si) = stream_by_name.get(em) else {
                    continue;
                };
                if let Some((gi, _)) = self.streams[si].mcast {
                    let members = self.mcast[gi as usize].members.clone();
                    for &m in &members {
                        self.streams[m].pipeline_triggered = true;
                    }
                    if seen_groups.insert(gi) {
                        emits.push(members[0]);
                    }
                } else {
                    self.streams[si].pipeline_triggered = true;
                    if !emits.contains(&si) {
                        emits.push(si);
                    }
                }
            }
            let mut periodic = None;
            let mut input_slots = Vec::new();
            match &p.trigger {
                PipelineTrigger::MipiChannel { channel } => {
                    if let Some(&ci) = mipi_by_name.get(channel) {
                        self.mipi_to_pipelines[ci].push(pi);
                    }
                }
                PipelineTrigger::EthStream { stream } => {
                    if let Some(&si) = stream_by_name.get(stream) {
                        self.stream_to_pipelines[si].push(pi);
                    }
                }
                PipelineTrigger::Periodic {
                    fps,
                    phase_s,
                    sync,
                    inputs,
                    require_fresh_input,
                } => {
                    periodic = Some(PeriodicRt {
                        fps: *fps,
                        phase_s: *phase_s,
                        sync: sync.clone(),
                        require_fresh_input: *require_fresh_input,
                    });
                    input_slots.resize(inputs.len(), InputSlot::default());
                    for (slot, inp) in inputs.iter().enumerate() {
                        match inp {
                            PipelineInput::MipiChannel { channel } => {
                                if let Some(&ci) = mipi_by_name.get(channel) {
                                    self.mipi_to_inputs[ci].push((pi, slot));
                                }
                            }
                            PipelineInput::EthStream { stream } => {
                                if let Some(&si) = stream_by_name.get(stream) {
                                    self.stream_to_inputs[si].push((pi, slot));
                                }
                            }
                        }
                    }
                }
            }
            let id_in_flight = self
                .obs
                .num(format!("{sys}.pipelines[{}].inFlight", p.name), "1", 0.0);
            let id_overrun_drops = self.obs.num(
                format!("{sys}.pipelines[{}].overrunDrops", p.name),
                "1",
                0.0,
            );
            let id_stale_ticks = periodic.is_some().then(|| {
                self.obs
                    .num(format!("{sys}.pipelines[{}].staleTicks", p.name), "1", 0.0)
            });
            self.pipelines.push(PipelineRt {
                name: p.name.clone(),
                ecu_name: p.ecu.clone(),
                ecu,
                processing_delay: p.processing_delay,
                decimation: p.decimation,
                max_in_flight: p.max_in_flight,
                emits,
                periodic,
                input_slots,
                trigger_count: 0,
                triggered: 0,
                emitted: 0,
                overrun_drops: 0,
                stale_ticks: 0,
                in_flight: 0,
                total_proc_ns: 0,
                id_in_flight,
                id_overrun_drops,
                id_stale_ticks,
            });
        }
    }

    fn domain_tick_clock(&self, ecu: usize, domain: Option<&str>) -> TickClock {
        let dom = domain
            .map(|name| self.spec.domain_index(name).expect("validated domain"))
            .unwrap_or(self.nodes[ecu].app_domain);
        TickClock::Clock {
            node: ecu,
            dom: Some(dom),
        }
    }

    fn external_tick_clock(&self, domain: Option<&str>) -> TickClock {
        let dom = domain
            .map(|name| self.spec.domain_index(name).expect("validated domain"))
            .unwrap_or(0);
        match self.domains[dom].gm {
            Some(gm) => TickClock::Clock {
                node: gm,
                dom: Some(dom),
            },
            None => TickClock::TrueTime,
        }
    }

    fn mipi_tick_clock(&self, ch: &MipiChannelRt) -> TickClock {
        match &ch.sync {
            FrameSync::FreeRunning => TickClock::MipiFreeRunning {
                drift_ppm: ch.drift_ppm,
            },
            FrameSync::DomainClock { domain } => {
                self.domain_tick_clock(ch.ecu, domain.as_deref())
            }
            FrameSync::ExternalSync { domain } => self.external_tick_clock(domain.as_deref()),
        }
    }

    fn pipeline_tick_clock(&self, ecu: usize, sync: &FrameSync) -> TickClock {
        match sync {
            FrameSync::FreeRunning => TickClock::Clock {
                node: ecu,
                dom: None,
            },
            FrameSync::DomainClock { domain } => self.domain_tick_clock(ecu, domain.as_deref()),
            FrameSync::ExternalSync { domain } => self.external_tick_clock(domain.as_deref()),
        }
    }

    fn get_clock(&self, node: usize, dom: Option<usize>) -> &Clock {
        match dom {
            None => &self.nodes[node].oscs[0],
            Some(d) => &self.nodes[node].domains[d].clock,
        }
    }

    fn initial_tick(&self, clk: TickClock, phase_s: f64, rate_hz: f64) -> (u64, u64) {
        match clk {
            TickClock::MipiFreeRunning { drift_ppm: None } | TickClock::TrueTime => {
                let k0 = (-phase_s * rate_hz).ceil().max(0.0) as u64;
                let t0 = s_to_ns(phase_s + k0 as f64 / rate_hz);
                (k0, t0)
            }
            TickClock::MipiFreeRunning {
                drift_ppm: Some(ppm),
            } => {
                let rate = 1.0 + ppm * 1e-6;
                let phase_ns = phase_s * 1e9;
                let period_ns = 1e9 / rate_hz;
                let k0 = (-phase_s * rate_hz * rate).ceil().max(0.0) as u64;
                let t0 = (phase_ns + (k0 as f64) * period_ns / rate)
                    .round()
                    .max(0.0) as u64;
                (k0, t0)
            }
            TickClock::Clock { node, dom } => {
                let c = self.get_clock(node, dom);
                let phase_ns = phase_s * 1e9;
                let period_ns = 1e9 / rate_hz;
                let l0 = c.read(0);
                let k0 = ((l0 - phase_ns) / period_ns).ceil().max(0.0) as u64;
                let t0 = c.true_at(phase_ns + k0 as f64 * period_ns);
                (k0, t0)
            }
        }
    }

    fn next_tick(
        &self,
        clk: TickClock,
        phase_s: f64,
        rate_hz: f64,
        now: u64,
        k: u64,
    ) -> (u64, u64) {
        match clk {
            TickClock::MipiFreeRunning { drift_ppm: None } | TickClock::TrueTime => {
                let next_k = k + 1;
                let next_t = s_to_ns(phase_s + next_k as f64 / rate_hz).max(now + 1);
                (next_k, next_t)
            }
            TickClock::MipiFreeRunning {
                drift_ppm: Some(ppm),
            } => {
                let rate = 1.0 + ppm * 1e-6;
                let phase_ns = phase_s * 1e9;
                let period_ns = 1e9 / rate_hz;
                let next_k = k + 1;
                let next_t = ((phase_ns + (next_k as f64) * period_ns / rate)
                    .round()
                    .max(0.0) as u64)
                    .max(now + 1);
                (next_k, next_t)
            }
            TickClock::Clock { node, dom } => {
                let c = self.get_clock(node, dom);
                let phase_ns = phase_s * 1e9;
                let period_ns = 1e9 / rate_hz;
                let mut next_k = k + 1;
                let mut next_t = c.true_at(phase_ns + next_k as f64 * period_ns);
                if next_t <= now {
                    let l_now = c.read(now);
                    let min_k = ((l_now - phase_ns) / period_ns).floor().max(0.0) as u64 + 1;
                    if min_k > next_k {
                        next_k = min_k;
                        next_t = c.true_at(phase_ns + next_k as f64 * period_ns);
                    }
                    next_t = next_t.max(now + 1);
                }
                (next_k, next_t)
            }
        }
    }

    pub(super) fn schedule_initial_mipi(&self, q: &mut EventQueue<Ev>) {
        for (ci, ch) in self.mipi_channels.iter().enumerate() {
            let clk = self.mipi_tick_clock(ch);
            let (k0, t0) = self.initial_tick(clk, ch.phase_s, ch.frame_rate_hz);
            q.schedule(
                SimTimeNs(t0),
                Ev::MipiFrameStart {
                    channel: ci as u32,
                    k: k0,
                },
            );
        }
    }

    pub(super) fn schedule_initial_pipelines(&self, q: &mut EventQueue<Ev>) {
        for (pi, p) in self.pipelines.iter().enumerate() {
            let Some(per) = &p.periodic else {
                continue;
            };
            let clk = self.pipeline_tick_clock(p.ecu, &per.sync);
            let (k0, t0) = self.initial_tick(clk, per.phase_s, per.fps);
            if t0 <= self.duration_ns {
                q.schedule(
                    SimTimeNs(t0),
                    Ev::PipelineTick {
                        pipeline: pi as u32,
                        k: k0,
                    },
                );
            }
        }
    }

    pub(super) fn on_mipi_frame_start(
        &mut self,
        now: u64,
        channel: u32,
        k: u64,
        q: &mut EventQueue<Ev>,
    ) {
        let ci = channel as usize;
        let (phase_s, frame_rate_hz, clk) = {
            let ch = &self.mipi_channels[ci];
            (ch.phase_s, ch.frame_rate_hz, self.mipi_tick_clock(ch))
        };
        let (next_k, next_t) = self.next_tick(clk, phase_s, frame_rate_hz, now, k);
        q.schedule(
            SimTimeNs(next_t),
            Ev::MipiFrameStart {
                channel,
                k: next_k,
            },
        );

        let counted = now >= self.obs.stats_from_ns;
        let ch = &mut self.mipi_channels[ci];
        if counted {
            ch.frames_sent += 1;
        }
        let fp = ch.fifo_port;
        let used = self.mipi_fifo_ports[fp];
        if ch
            .rx_fifo_bytes
            .is_some_and(|cap| used + ch.bytes_per_frame > cap)
        {
            if counted {
                ch.fifo_drops += 1;
            }
            let id = ch.id_fifo_drops;
            self.obs.add(now, id, 1.0);
            return;
        }
        self.mipi_fifo_ports[fp] += ch.bytes_per_frame;
        let wire_s = ch.bytes_per_frame * 8.0 / (ch.lanes as f64 * ch.lane_rate_bps);
        let active_s = ch.active_fraction / ch.frame_rate_hz;
        let transfer_ns = s_to_ns(wire_s.max(active_s));
        q.schedule(
            SimTimeNs(now + transfer_ns),
            Ev::MipiFrameEnd {
                channel,
                origin_ns: now,
                transfer_ns,
            },
        );
    }

    pub(super) fn on_mipi_frame_end(
        &mut self,
        now: u64,
        channel: u32,
        origin_ns: u64,
        transfer_ns: u64,
        q: &mut EventQueue<Ev>,
    ) {
        let ci = channel as usize;
        let fp = self.mipi_channels[ci].fifo_port;
        let bytes = self.mipi_channels[ci].bytes_per_frame;
        self.mipi_fifo_ports[fp] = (self.mipi_fifo_ports[fp] - bytes).max(0.0);

        let id = {
            let ch = &mut self.mipi_channels[ci];
            if origin_ns >= self.obs.stats_from_ns {
                ch.frames_received += 1;
                ch.total_transfer_ns += transfer_ns;
            }
            ch.id_received
        };
        self.obs.add(now, id, 1.0);

        let pipes = self.mipi_to_pipelines[ci].clone();
        for pi in pipes {
            self.notify_pipeline(now, pi, origin_ns, q);
        }
        for &(pi, slot) in &self.mipi_to_inputs[ci] {
            self.pipelines[pi].record_input(slot, origin_ns);
        }
    }

    pub(super) fn trigger_eth_pipelines(
        &mut self,
        now: u64,
        si: usize,
        origin_ns: u64,
        q: &mut EventQueue<Ev>,
    ) {
        let pipes = self.stream_to_pipelines[si].clone();
        for pi in pipes {
            self.notify_pipeline(now, pi, origin_ns, q);
        }
        for &(pi, slot) in &self.stream_to_inputs[si] {
            self.pipelines[pi].record_input(slot, origin_ns);
        }
    }

    pub(super) fn on_pipeline_tick(
        &mut self,
        now: u64,
        pipeline: u32,
        k: u64,
        q: &mut EventQueue<Ev>,
    ) {
        let pi = pipeline as usize;
        let (ecu, fps, phase_s, sync, require_fresh) = {
            let p = &self.pipelines[pi];
            let per = p.periodic.as_ref().expect("periodic pipeline");
            (
                p.ecu,
                per.fps,
                per.phase_s,
                per.sync.clone(),
                per.require_fresh_input,
            )
        };
        let clk = self.pipeline_tick_clock(ecu, &sync);
        let (next_k, next_t) = self.next_tick(clk, phase_s, fps, now, k);
        if next_t <= self.duration_ns {
            q.schedule(
                SimTimeNs(next_t),
                Ev::PipelineTick {
                    pipeline,
                    k: next_k,
                },
            );
        }

        let counted = now >= self.obs.stats_from_ns;
        let mut stale_obs = None;
        let origin_ns = {
            let p = &mut self.pipelines[pi];
            let origin = if p.input_slots.is_empty() {
                now
            } else if p.input_slots.iter().any(|s| s.fresh) {
                p.input_slots
                    .iter()
                    .filter(|s| s.fresh)
                    .filter_map(|s| s.latest_origin_ns)
                    .min()
                    .unwrap_or(now)
            } else {
                if counted {
                    p.stale_ticks += 1;
                }
                if let Some(id) = p.id_stale_ticks {
                    stale_obs = Some((id, p.stale_ticks as f64));
                }
                if require_fresh {
                    if let Some((id, v)) = stale_obs {
                        self.obs.set(now, id, v);
                    }
                    return;
                }
                p.input_slots
                    .iter()
                    .filter_map(|s| s.latest_origin_ns)
                    .max()
                    .unwrap_or(now)
            };
            for slot in &mut p.input_slots {
                slot.fresh = false;
            }
            origin
        };
        if let Some((id, v)) = stale_obs {
            self.obs.set(now, id, v);
        }
        self.notify_pipeline(now, pi, origin_ns, q);
    }

    fn notify_pipeline(
        &mut self,
        now: u64,
        pi: usize,
        origin_ns: u64,
        q: &mut EventQueue<Ev>,
    ) {
        let counted = now >= self.obs.stats_from_ns;
        let ecu = self.pipelines[pi].ecu;
        let delay_spec = self.pipelines[pi].processing_delay;
        let p = &mut self.pipelines[pi];
        p.trigger_count += 1;
        if counted {
            p.triggered += 1;
        }
        if !p.trigger_count.is_multiple_of(p.decimation as u64) {
            return;
        }
        if p.max_in_flight.is_some_and(|cap| p.in_flight >= cap) {
            if counted {
                p.overrun_drops += 1;
            }
            let id = p.id_overrun_drops;
            self.obs.add(now, id, 1.0);
            return;
        }
        p.in_flight += 1;
        let (id_in_flight, val) = (p.id_in_flight, p.in_flight as f64);
        self.obs.set(now, id_in_flight, val);

        let proc_ns = s_to_ns(self.nodes[ecu].rng.sample(&delay_spec));
        q.schedule(
            SimTimeNs(now + proc_ns),
            Ev::PipelineComplete {
                pipeline: pi as u32,
                origin_ns,
                proc_ns,
            },
        );
    }

    pub(super) fn on_pipeline_complete(
        &mut self,
        now: u64,
        pipeline: u32,
        origin_ns: u64,
        proc_ns: u64,
        q: &mut EventQueue<Ev>,
    ) {
        let pi = pipeline as usize;
        let (id_in_flight, val, emits) = {
            let p = &mut self.pipelines[pi];
            p.in_flight = p.in_flight.saturating_sub(1);
            if now.saturating_sub(proc_ns) >= self.obs.stats_from_ns {
                p.emitted += 1;
                p.total_proc_ns += proc_ns;
            }
            (p.id_in_flight, p.in_flight as f64, p.emits.clone())
        };
        self.obs.set(now, id_in_flight, val);
        for si in emits {
            self.release_stream_once(now, si, origin_ns, q);
        }
    }

    pub(super) fn accept_rx_sink(&mut self, now: u64, node: usize, bytes: f64) -> bool {
        let Some(sink) = self.nodes[node].rx_sink.as_mut() else {
            return true;
        };
        let dt_s = now.saturating_sub(sink.last_ns) as f64 * 1e-9;
        sink.queued_b = (sink.queued_b - dt_s * (sink.rate_bps / 8.0)).max(0.0);
        sink.last_ns = now;
        if sink.queued_b + bytes > sink.buffer_b {
            sink.drops += 1;
            let id = sink.id_drops;
            self.obs.add(now, id, 1.0);
            false
        } else {
            sink.queued_b += bytes;
            true
        }
    }

    pub(super) fn mipi_summaries(&self) -> Vec<MipiChannelSummary> {
        self.mipi_channels
            .iter()
            .map(|c| MipiChannelSummary {
                name: c.name.clone(),
                camera: c.camera.clone(),
                ecu: c.ecu_name.clone(),
                port: c.port.clone(),
                frames_sent: c.frames_sent,
                frames_received: c.frames_received,
                fifo_drops: c.fifo_drops,
                mean_transfer_s: if c.frames_received > 0 {
                    (c.total_transfer_ns as f64 / c.frames_received as f64) * 1e-9
                } else {
                    0.0
                },
            })
            .collect()
    }

    pub(super) fn pipeline_summaries(&self) -> Vec<PipelineSummary> {
        self.pipelines
            .iter()
            .map(|p| PipelineSummary {
                name: p.name.clone(),
                ecu: p.ecu_name.clone(),
                triggered: p.triggered,
                emitted: p.emitted,
                overrun_drops: p.overrun_drops,
                stale_ticks: p.stale_ticks,
                mean_processing_s: if p.emitted > 0 {
                    (p.total_proc_ns as f64 / p.emitted as f64) * 1e-9
                } else {
                    0.0
                },
            })
            .collect()
    }

    pub(super) fn total_storage_drops(&self) -> u64 {
        self.nodes
            .iter()
            .filter_map(|n| n.rx_sink.as_ref().map(|s| s.drops))
            .sum()
    }
}
