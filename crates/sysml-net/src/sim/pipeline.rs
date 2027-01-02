//! Phase 3 & 5: MIPI CSI-2 camera channels, reactive and periodic clock-synced ECU
//! processing pipelines, and end-station RX/storage sink leaky-bucket admission.

use crate::net::Bytes;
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
    #[serde(default, skip_serializing_if = "super::summary::is_zero_u64")]
    pub stale_ticks: u64,
    /// From its trigger to its result, with the time it waits for the CPU.
    pub mean_processing_s: f64,
    /// The longest; for a pipeline on a station with a processor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_processing_s: Option<f64>,
}

/// A MIPI channel during a run.
struct MipiChannelRt {
    spec: MipiChannelSpec,
    ecu: usize,
    /// The receive buffer it fills: that of its input port (`Pipelines::fifo_b`).
    fifo: usize,
    frames_sent: u64,
    frames_received: u64,
    fifo_drops: u64,
    total_transfer_ns: u64,
    id_received: StateId,
    id_fifo_drops: StateId,
}

/// The newest frame of one input of a periodic pipeline.
#[derive(Clone, Copy, Default)]
struct InputSlot {
    latest_origin_ns: Option<u64>,
    fresh: bool,
    bytes: u64,
}

/// A processing pipeline during a run.
struct PipelineRt {
    spec: PipelineSpec,
    ecu: usize,
    /// The streams it releases (of a multicast group, the one that releases it).
    emits: Vec<usize>,
    input_slots: Vec<InputSlot>,
    trigger_count: u64,
    triggered: u64,
    emitted: u64,
    overrun_drops: u64,
    stale_ticks: u64,
    in_flight: u32,
    /// When its station last lost its power: a run that began before has no end.
    stopped_ns: Option<u64>,
    total_proc_ns: u64,
    max_proc_ns: u64,
    id_in_flight: StateId,
    id_overrun_drops: StateId,
    id_stale_ticks: Option<StateId>,
}

/// Where the frames that a pipeline works on come from (an index in the channels or streams).
#[derive(Clone, Copy)]
enum Source {
    Channel(usize),
    Stream(usize),
}

/// The pipelines that read a source.
#[derive(Default, Clone)]
struct Readers {
    /// Those that a frame triggers.
    triggered: Vec<usize>,
    /// Those that look at it at their next tick, and in which input slot.
    inputs: Vec<(usize, usize)>,
}

/// Cameras on MIPI channels and the pipelines that work on frames.
#[derive(Default)]
pub(super) struct Pipelines {
    channels: Vec<MipiChannelRt>,
    /// Bytes in the receive buffer of each MIPI input port.
    fifo_b: Vec<f64>,
    list: Vec<PipelineRt>,
    channel_readers: Vec<Readers>,
    stream_readers: Vec<Readers>,
}

impl MipiChannelRt {
    fn new(
        spec: &MipiChannelSpec,
        (ecu, fifo): (usize, usize),
        sys: &str,
        obs: &mut Observer,
    ) -> Self {
        let path = format!("{sys}.mipi[{}]", spec.name);
        Self {
            ecu,
            fifo,
            frames_sent: 0,
            frames_received: 0,
            fifo_drops: 0,
            total_transfer_ns: 0,
            id_received: obs.num(format!("{path}.framesReceived"), "1", 0.0),
            id_fifo_drops: obs.num(format!("{path}.fifoDrops"), "1", 0.0),
            spec: spec.clone(),
        }
    }

    /// How long one frame takes: what the lanes need, or the camera's readout if that is longer.
    fn transfer_ns(&self) -> u64 {
        let ch = &self.spec;
        let wire_s = ch.bytes_per_frame / (ch.lanes as f64 * ch.lane_rate_bps);
        let active_s = Seconds(ch.active_fraction.clamp(0.0, 1.0) / ch.frame_rate_hz.0);
        s_to_ns(wire_s.max(active_s))
    }
}

impl PipelineRt {
    fn new(spec: PipelineSpec, ecu: usize, sys: &str, obs: &mut Observer) -> Self {
        let path = format!("{sys}.pipelines[{}]", spec.name);
        let inputs = match &spec.trigger {
            PipelineTrigger::Periodic { inputs, .. } => Some(inputs.len()),
            _ => None,
        };
        Self {
            ecu,
            emits: Vec::new(),
            input_slots: vec![InputSlot::default(); inputs.unwrap_or(0)],
            trigger_count: 0,
            triggered: 0,
            emitted: 0,
            overrun_drops: 0,
            stale_ticks: 0,
            in_flight: 0,
            stopped_ns: None,
            total_proc_ns: 0,
            max_proc_ns: 0,
            id_in_flight: obs.num(format!("{path}.inFlight"), "1", 0.0),
            id_overrun_drops: obs.num(format!("{path}.overrunDrops"), "1", 0.0),
            id_stale_ticks: inputs.map(|_| obs.num(format!("{path}.staleTicks"), "1", 0.0)),
            spec,
        }
    }

    /// The release time of the frame that a tick at `now` works on. `None`: it has no new input
    /// and needs one.
    fn on_tick(&mut self, now: u64, require_fresh: bool, obs: &mut Observer) -> Option<u64> {
        let slots = &mut self.input_slots;
        if slots.is_empty() {
            return Some(now);
        }
        let origin_ns = if slots.iter().any(|s| s.fresh) {
            let fresh = slots.iter().filter(|s| s.fresh);
            fresh.filter_map(|s| s.latest_origin_ns).min()
        } else {
            if now >= obs.stats_from_ns {
                self.stale_ticks += 1;
            }
            if let Some(id) = self.id_stale_ticks {
                obs.set(now, id, self.stale_ticks as f64);
            }
            if require_fresh {
                return None;
            }
            slots.iter().filter_map(|s| s.latest_origin_ns).max()
        };
        for slot in slots {
            slot.fresh = false;
        }
        Some(origin_ns.unwrap_or(now))
    }

    /// Take a trigger. True if the pipeline starts work on it: it neither skips it
    /// (`decimation`) nor is too busy (`maxInFlight`).
    fn on_trigger(&mut self, now: u64, obs: &mut Observer) -> bool {
        let counted = u64::from(now >= obs.stats_from_ns);
        self.trigger_count += 1;
        self.triggered += counted;
        if !(self.trigger_count).is_multiple_of(self.spec.decimation as u64) {
            return false;
        }
        if (self.spec.max_in_flight).is_some_and(|cap| self.in_flight >= cap) {
            self.overrun_drops += counted;
            obs.add(now, self.id_overrun_drops, 1.0);
            return false;
        }
        self.in_flight += 1;
        obs.set(now, self.id_in_flight, self.in_flight as f64);
        true
    }

    /// How much its input is, all sources together.
    fn input_b(&self) -> u64 {
        self.input_slots.iter().map(|s| s.bytes).sum()
    }

    /// Work that took `proc_ns` is done.
    fn on_done(&mut self, now: u64, proc_ns: u64, obs: &mut Observer) {
        self.in_flight = self.in_flight.saturating_sub(1);
        if now.saturating_sub(proc_ns) >= obs.stats_from_ns {
            self.emitted += 1;
            self.total_proc_ns += proc_ns;
            self.max_proc_ns = self.max_proc_ns.max(proc_ns);
        }
        obs.set(now, self.id_in_flight, self.in_flight as f64);
    }
}

/// The mean of `count` times (s), 0 without any.
fn mean_s(total_ns: u64, count: u64) -> f64 {
    if count == 0 {
        return 0.0;
    }
    (total_ns as f64 / count as f64) * 1e-9
}

impl Pipelines {
    fn readers(&mut self, source: Source) -> &mut Readers {
        match source {
            Source::Channel(i) => &mut self.channel_readers[i],
            Source::Stream(i) => &mut self.stream_readers[i],
        }
    }

    pub(super) fn read_stream(&self, stream: usize) -> bool {
        let r = &self.stream_readers[stream];
        !(r.triggered.is_empty() && r.inputs.is_empty())
    }

    /// The camera of channel `ci` starts a frame. How long its transfer takes, or `None` if the
    /// receive buffer has no room for it.
    fn start_transfer(&mut self, now: u64, ci: usize, obs: &mut Observer) -> Option<u64> {
        let ch = &mut self.channels[ci];
        let counted = u64::from(now >= obs.stats_from_ns);
        ch.frames_sent += counted;
        let filled = self.fifo_b[ch.fifo] + ch.spec.bytes_per_frame.0;
        if ch.spec.rx_fifo_bytes.is_some_and(|cap| filled > cap.0) {
            ch.fifo_drops += counted;
            obs.add(now, ch.id_fifo_drops, 1.0);
            return None;
        }
        self.fifo_b[ch.fifo] = filled;
        Some(ch.transfer_ns())
    }

    fn end_transfer(&mut self, now: u64, ci: usize, transfer_ns: u64, obs: &mut Observer) {
        let ch = &mut self.channels[ci];
        let fifo = &mut self.fifo_b[ch.fifo];
        *fifo = (*fifo - ch.spec.bytes_per_frame.0).max(0.0);
        if now - transfer_ns >= obs.stats_from_ns {
            ch.frames_received += 1;
            ch.total_transfer_ns += transfer_ns;
        }
        obs.add(now, ch.id_received, 1.0);
    }

    /// A run comes to nothing: there is no room for it.
    pub(super) fn give_up(&mut self, now: u64, pipeline: u32, obs: &mut Observer) {
        let p = &mut self.list[pipeline as usize];
        p.in_flight = p.in_flight.saturating_sub(1);
        obs.set(now, p.id_in_flight, p.in_flight as f64);
    }

    /// Station `node` lost its power: what its pipelines had to work on is gone, and so are
    /// their runs.
    pub(super) fn stop(&mut self, now: u64, node: usize, obs: &mut Observer) {
        for p in self.list.iter_mut().filter(|p| p.ecu == node) {
            p.input_slots.fill(InputSlot::default());
            p.stopped_ns = Some(now);
            p.in_flight = 0;
            obs.set(now, p.id_in_flight, 0.0);
        }
    }

    pub(super) fn channel_summaries(&self) -> Vec<MipiChannelSummary> {
        (self.channels.iter())
            .map(|c| MipiChannelSummary {
                name: c.spec.name.clone(),
                camera: c.spec.camera.clone(),
                ecu: c.spec.ecu.clone(),
                port: c.spec.port.clone(),
                frames_sent: c.frames_sent,
                frames_received: c.frames_received,
                fifo_drops: c.fifo_drops,
                mean_transfer_s: mean_s(c.total_transfer_ns, c.frames_received),
            })
            .collect()
    }

    /// `on_cpu`: which nodes have a processor.
    pub(super) fn summaries(&self, on_cpu: impl Fn(usize) -> bool) -> Vec<PipelineSummary> {
        (self.list.iter())
            .map(|p| PipelineSummary {
                name: p.spec.name.clone(),
                ecu: p.spec.ecu.clone(),
                triggered: p.triggered,
                emitted: p.emitted,
                overrun_drops: p.overrun_drops,
                stale_ticks: p.stale_ticks,
                mean_processing_s: mean_s(p.total_proc_ns, p.emitted),
                max_processing_s: on_cpu(p.ecu).then_some(p.max_proc_ns as f64 * 1e-9),
            })
            .collect()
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
            if !(rate >= BitsPerSecond(0.0) && rate.is_finite()) {
                return Err(format!("{sys}.{}.stack: invalid rx_sink_rate_bps", n.name));
            }
        }
        if let Some(buf) = n.host.rx_sink_buffer_b {
            if !(buf >= Bytes(0.0) && buf.is_finite()) {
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
        if !(ch.lane_rate_bps > BitsPerSecond(0.0) && ch.lane_rate_bps.is_finite()) {
            return Err(format!("{sys}.{}: MIPI lane_rate_bps must be > 0", ch.name));
        }
        if !(ch.frame_rate_hz > Hertz(0.0) && ch.frame_rate_hz.is_finite()) {
            return Err(format!("{sys}.{}: MIPI frame_rate_hz must be > 0", ch.name));
        }
        if !(ch.bytes_per_frame > Bytes(0.0) && ch.bytes_per_frame.is_finite()) {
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
            if !(fifo >= Bytes(0.0) && fifo.is_finite()) {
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
            return Err(format!(
                "{sys}.{}: pipeline decimation must be >= 1",
                p.name
            ));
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
                if !(*fps > Hertz(0.0) && fps.is_finite()) {
                    return Err(format!("{sys}.{}: pipeline fps must be > 0", p.name));
                }
                if !(*phase_s >= Seconds(0.0) && phase_s.is_finite()) {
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
        let mut fifos: HashMap<(usize, &str), usize> = HashMap::new();
        for ch in &self.spec.mipi_channels {
            let ecu = self.spec.node_index(&ch.ecu).expect("validated ecu");
            let next = fifos.len();
            let fifo = *fifos.entry((ecu, &ch.port)).or_insert(next);
            let ch = MipiChannelRt::new(ch, (ecu, fifo), &sys, &mut self.obs);
            self.pipelines.channels.push(ch);
        }
        self.pipelines.fifo_b = vec![0.0; fifos.len()];
        self.pipelines.channel_readers = vec![Readers::default(); self.spec.mipi_channels.len()];
        self.pipelines.stream_readers = vec![Readers::default(); self.streams.len()];

        for (pi, p) in self.spec.pipelines.clone().into_iter().enumerate() {
            self.read_sources(pi, &p.trigger);
            let ecu = self.spec.node_index(&p.ecu).expect("validated ecu");
            let mut rt = PipelineRt::new(p, ecu, &sys, &mut self.obs);
            rt.emits = self.streams_released(&rt.spec.emits);
            self.pipelines.list.push(rt);
        }
    }

    /// Note at each source that pipeline `pi` reads it.
    fn read_sources(&mut self, pi: usize, trigger: &PipelineTrigger) {
        match trigger {
            PipelineTrigger::MipiChannel { channel } => {
                let source = self.channel_source(channel);
                self.pipelines.readers(source).triggered.push(pi);
            }
            PipelineTrigger::EthStream { stream } => {
                let source = self.stream_source(stream);
                self.pipelines.readers(source).triggered.push(pi);
            }
            PipelineTrigger::Periodic { inputs, .. } => {
                for (slot, input) in inputs.iter().enumerate() {
                    let source = match input {
                        PipelineInput::MipiChannel { channel } => self.channel_source(channel),
                        PipelineInput::EthStream { stream } => self.stream_source(stream),
                    };
                    self.pipelines.readers(source).inputs.push((pi, slot));
                }
            }
        }
    }

    fn channel_source(&self, name: &str) -> Source {
        let mut channels = self.spec.mipi_channels.iter();
        Source::Channel(channels.position(|c| c.name == name).expect("validated"))
    }

    fn stream_source(&self, name: &str) -> Source {
        let mut streams = self.streams.iter();
        Source::Stream(streams.position(|s| s.name == name).expect("validated"))
    }

    /// The streams that a pipeline which emits `names` releases: one per multicast group. All of
    /// them wait for the pipeline from now on.
    fn streams_released(&mut self, names: &[String]) -> Vec<usize> {
        let mut released = Vec::new();
        for name in names {
            let Source::Stream(si) = self.stream_source(name) else {
                unreachable!("a stream")
            };
            let together = match self.streams[si].mcast {
                Some((g, _)) => self.multicast.groups[g as usize].members.clone(),
                None => vec![si],
            };
            if !released.contains(&together[0]) {
                released.push(together[0]);
            }
            for si in together {
                self.streams[si].pipeline_triggered = true;
            }
        }
        released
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
        match self.gptp.domains[dom].gm {
            Some(gm) => TickClock::Clock {
                node: gm,
                dom: Some(dom),
            },
            None => TickClock::TrueTime,
        }
    }

    fn mipi_tick_clock(&self, ch: &MipiChannelRt) -> TickClock {
        match &ch.spec.sync {
            FrameSync::FreeRunning => TickClock::MipiFreeRunning {
                drift_ppm: ch.spec.drift_ppm,
            },
            FrameSync::DomainClock { domain } => self.domain_tick_clock(ch.ecu, domain.as_deref()),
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
                let t0 = s_to_ns(Seconds(phase_s + k0 as f64 / rate_hz));
                (k0, t0)
            }
            TickClock::MipiFreeRunning {
                drift_ppm: Some(ppm),
            } => {
                let rate = 1.0 + ppm * 1e-6;
                let phase_ns = phase_s * 1e9;
                let period_ns = 1e9 / rate_hz;
                let k0 = (-phase_s * rate_hz * rate).ceil().max(0.0) as u64;
                let t0 = (phase_ns + (k0 as f64) * period_ns / rate).round().max(0.0) as u64;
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
                let next_t = s_to_ns(Seconds(phase_s + next_k as f64 / rate_hz)).max(now + 1);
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
        for (ci, ch) in self.pipelines.channels.iter().enumerate() {
            let clk = self.mipi_tick_clock(ch);
            let (k, t) = self.initial_tick(clk, ch.spec.phase_s.0, ch.spec.frame_rate_hz.0);
            let channel = ci as u32;
            q.schedule(SimTimeNs(t), Ev::MipiFrameStart { channel, k });
        }
    }

    pub(super) fn schedule_initial_pipelines(&self, q: &mut EventQueue<Ev>) {
        for (pi, p) in self.pipelines.list.iter().enumerate() {
            let PipelineTrigger::Periodic {
                fps, phase_s, sync, ..
            } = &p.spec.trigger
            else {
                continue;
            };
            let clk = self.pipeline_tick_clock(p.ecu, sync);
            self.schedule_tick(pi as u32, self.initial_tick(clk, phase_s.0, fps.0), q);
        }
    }

    fn schedule_tick(&self, pipeline: u32, (k, t): (u64, u64), q: &mut EventQueue<Ev>) {
        if t <= self.time.end_ns {
            q.schedule(SimTimeNs(t), Ev::PipelineTick { pipeline, k });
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
        let ch = &self.pipelines.channels[ci];
        let (phase_s, rate_hz) = (ch.spec.phase_s, ch.spec.frame_rate_hz);
        let (k, t) = self.next_tick(self.mipi_tick_clock(ch), phase_s.0, rate_hz.0, now, k);
        q.schedule(SimTimeNs(t), Ev::MipiFrameStart { channel, k });

        if let Some(transfer_ns) = self.pipelines.start_transfer(now, ci, &mut self.obs) {
            let end = Ev::MipiFrameEnd {
                channel,
                origin_ns: now,
                transfer_ns,
            };
            q.schedule(SimTimeNs(now + transfer_ns), end);
        }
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
        self.pipelines
            .end_transfer(now, ci, transfer_ns, &mut self.obs);
        let bytes = self.pipelines.channels[ci].spec.bytes_per_frame.0 as u64;
        self.on_new_input(now, Source::Channel(ci), bytes, origin_ns, q);
    }

    pub(super) fn trigger_eth_pipelines(
        &mut self,
        now: u64,
        (stream, frame): (u32, u32),
        bytes: u32,
        origin_ns: u64,
        q: &mut EventQueue<Ev>,
    ) {
        let si = stream as usize;
        self.forget_parts(now, si, frame);
        self.on_new_input(now, Source::Stream(si), u64::from(bytes), origin_ns, q);
    }

    /// `bytes` of new input: it triggers some pipelines, and others find it at their next tick.
    fn on_new_input(
        &mut self,
        now: u64,
        source: Source,
        bytes: u64,
        origin_ns: u64,
        q: &mut EventQueue<Ev>,
    ) {
        let Readers {
            mut triggered,
            mut inputs,
        } = self.pipelines.readers(source).clone();
        triggered.retain(|&pi| self.runs(self.pipelines.list[pi].ecu));
        inputs.retain(|&(pi, _)| self.runs(self.pipelines.list[pi].ecu));
        for pi in triggered {
            self.notify_pipeline(now, pi, origin_ns, (bytes, bytes), q);
        }
        for (pi, slot) in inputs {
            let p = &self.pipelines.list[pi];
            let (ecu, before) = (p.ecu, p.input_slots[slot].bytes);
            if self.keeps_input(now, ecu, before, bytes) {
                self.pipelines.list[pi].input_slots[slot] = InputSlot {
                    latest_origin_ns: Some(origin_ns),
                    fresh: true,
                    bytes,
                };
            }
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
        let p = &self.pipelines.list[pi];
        let PipelineTrigger::Periodic {
            fps,
            phase_s,
            sync,
            require_fresh_input,
            ..
        } = &p.spec.trigger
        else {
            unreachable!("only a periodic pipeline ticks")
        };
        let require_fresh = *require_fresh_input;
        let clk = self.pipeline_tick_clock(p.ecu, sync);
        self.schedule_tick(pipeline, self.next_tick(clk, phase_s.0, fps.0, now, k), q);

        let ecu = self.pipelines.list[pi].ecu;
        if !self.runs(ecu) {
            return;
        }
        let p = &mut self.pipelines.list[pi];
        if let Some(origin_ns) = p.on_tick(now, require_fresh, &mut self.obs) {
            // Its input stays where it is, for the next run if nothing newer comes.
            let input = (p.input_b(), 0);
            self.notify_pipeline(now, pi, origin_ns, input, q);
        }
    }

    /// `input`: how many bytes there are to work on, and how many of them the run holds itself.
    fn notify_pipeline(
        &mut self,
        now: u64,
        pi: usize,
        origin_ns: u64,
        input: (u64, u64),
        q: &mut EventQueue<Ev>,
    ) {
        let p = &mut self.pipelines.list[pi];
        if !p.on_trigger(now, &mut self.obs) {
            return;
        }
        if self.nodes[p.ecu].cpu.is_some() {
            let at = (p.ecu, pi);
            if !self.cpu_runs(now, at, origin_ns, input, q) {
                self.pipelines.give_up(now, pi as u32, &mut self.obs);
            }
            return;
        }
        let rng = &mut self.nodes[p.ecu].rng;
        let proc_ns = s_to_ns(rng.sample(&p.spec.processing_delay));
        let done = Ev::PipelineComplete {
            pipeline: pi as u32,
            origin_ns,
            proc_ns,
        };
        q.schedule(SimTimeNs(now + proc_ns), done);
    }

    pub(super) fn on_pipeline_complete(
        &mut self,
        now: u64,
        pipeline: u32,
        origin_ns: u64,
        proc_ns: u64,
        q: &mut EventQueue<Ev>,
    ) {
        let p = &mut self.pipelines.list[pipeline as usize];
        if p.stopped_ns.is_some_and(|t| now - proc_ns <= t) {
            return;
        }
        p.on_done(now, proc_ns, &mut self.obs);
        for si in p.emits.clone() {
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

    pub(super) fn total_storage_drops(&self) -> u64 {
        self.nodes
            .iter()
            .filter_map(|n| n.rx_sink.as_ref().map(|s| s.drops))
            .sum()
    }
}
