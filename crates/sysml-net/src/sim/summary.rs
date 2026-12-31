//! What a run comes to: the numbers for each stream, clock, queue and port.

use super::*;
use sysml_ir::Verdict;

/// Per-stream results.
#[derive(Debug, Clone, Serialize)]
pub struct StreamSummary {
    pub name: String,
    pub talker: String,
    pub listener: String,
    pub criticality: String,
    pub path: Vec<String>,
    /// Frames released after warmup (all counts and latencies below are after warmup).
    pub frames_released: u64,
    /// Release of the frame -> its last byte delivered (includes the talker's own spreading).
    pub frame_span_max_s: Option<f64>,
    pub frames_delivered: u64,
    pub frames_lost: u64,
    pub deadline_s: Option<f64>,
    pub deadline_misses: u64,
    pub in_flight_at_end: u64,
    /// Per frame: the worst datagram latency (datagram release -> last fragment delivered).
    /// The deadline applies to this.
    pub latency_min_s: Option<f64>,
    pub latency_mean_s: Option<f64>,
    pub latency_p99_s: Option<f64>,
    pub latency_max_s: Option<f64>,
    /// Multicast group the stream was sent in (one transmission for all its listeners).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub multicast_group: Option<String>,
    /// End-to-end mean latency from pipeline origin timestamp (`origin_ns`), when emitted by a pipeline.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub e2e_mean_s: Option<f64>,
    /// End-to-end max latency from pipeline origin timestamp (`origin_ns`), when emitted by a pipeline.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub e2e_max_s: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClockSummary {
    pub node: String,
    /// The gPTP domain, when the network has several: a node has one row per domain. Every node
    /// has a row for the main domain; the rows of the other domains follow.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    /// The node's clock it runs on, when that is not the main one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clock: Option<String>,
    pub is_grandmaster: bool,
    /// False for transparent bridges: they forward gPTP and their clock free-runs.
    pub gptp_member: bool,
    pub drift_ppm: f64,
    pub servo_state: String,
    pub syncs_received: u64,
    /// Time of the last Sync this clock's servo used; `None` for a gPTP slave that never
    /// received one (and for the grandmaster and non-members).
    pub last_sync_s: Option<f64>,
    pub max_abs_offset_after_settle_s: f64,
    pub mean_link_delay_s: Option<f64>,
    pub neighbor_rate_ratio: Option<f64>,
    pub pdelay_lost: u64,
}

/// A node in two gPTP domains records both its clocks, so logs in one time base can be converted
/// to the other offline. This is how well that record converts.
#[derive(Debug, Clone, Serialize)]
pub struct CrossDomainSummary {
    pub node: String,
    /// The node's own time domain, and the other one.
    pub from: String,
    pub to: String,
    /// Pairs sampled after both domains' settle times.
    pub samples: u64,
    /// Recorded minus true difference between the two grandmasters' times.
    pub max_abs_error_after_settle_s: f64,
    /// The same at the end of the run.
    pub last_error_s: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct QueueSummary {
    pub path: String,
    pub max_occupancy_b: f64,
    /// Frames transmitted from this queue over the whole run. Summed over a port's queues this
    /// equals `PortSummary::tx_frames`. (The `queues[q].frames` state is the queue depth instead.)
    pub frames: u64,
    pub drops: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PortSummary {
    pub path: String,
    pub speed_bps: f64,
    pub utilization: f64,
    pub tx_frames: u64,
    pub queues: Vec<QueueSummary>,
    /// gPTP ports: this port's own Pdelay measurement of its link (802.1AS measures every link
    /// from both ends).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pdelay: Option<PortPdelaySummary>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PortPdelaySummary {
    pub requests: u32,
    pub mean_link_delay_s: f64,
    pub neighbor_rate_ratio: f64,
    pub lost: u64,
    pub as_capable: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RequirementVerdict {
    pub id: String,
    pub status: Verdict,
    pub measured: String,
    pub limit: String,
    /// Where to look when it fails; see [`Failure`].
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
}

/// What shows a failed requirement: `net-query RUN <state> --at <at_s>` prints it.
#[derive(Debug, Clone, Serialize)]
pub struct Failure {
    /// Path of a state: the clock that is off, or the stream's count of lost or late frames.
    pub state: String,
    /// The worst offset, the first lost or late frame, or the end of the run.
    pub at_s: f64,
}

pub(super) fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

#[derive(Debug, Clone, Serialize)]
pub struct RunSummary {
    pub system: String,
    pub duration_s: f64,
    pub warmup_s: f64,
    pub seed: u64,
    pub trace_level: TraceLevel,
    pub events: u64,
    pub states: usize,
    pub streams: Vec<StreamSummary>,
    pub clocks: Vec<ClockSummary>,
    /// One per node and further domain, for the nodes that several gPTP domains reach.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cross_domain: Vec<CrossDomainSummary>,
    pub ports: Vec<PortSummary>,
    /// One per switch with a management controller.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub management: Vec<ManagementSummary>,
    /// One per station with a processor.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub processors: Vec<ProcessorSummary>,
    /// How the network came up, if something in it was not there from the start.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub startup: Option<StartupSummary>,
    /// SOME/IP services: when each client found the service and got its first event.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<ServiceSummary>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub mipi_channels: Vec<MipiChannelSummary>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pipelines: Vec<PipelineSummary>,
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub storage_drops: u64,
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub external_delivered: u64,
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub external_dropped: u64,
    pub requirements: Vec<RequirementVerdict>,
    pub status: Verdict,
    pub warnings: Vec<String>,
}

impl NetSim {
    pub(super) fn on_sample(&mut self, now: u64, q: &mut EventQueue<Ev>) {
        self.wander(now);
        for d in 0..self.gptp.domains.len() {
            if self.gptp.domains[d].gm.is_none() {
                continue;
            }
            let gm_t = self.gm_time(d, now);
            for i in 0..self.nodes.len() {
                let nd = &self.nodes[i].domains[d];
                if nd.ids.is_some() {
                    let off = (nd.clock.read(now) - gm_t) * 1e-9;
                    self.note_true_offset(now, i, d, off);
                }
            }
        }
        self.sample_cross_clocks(now);
        q.schedule(SimTimeNs(now + self.time.sample_ns), Ev::Sample);
    }

    pub(super) fn summary(&mut self) -> RunSummary {
        let streams: Vec<_> = self
            .streams
            .iter()
            .map(|s| self.stream_summary(s))
            .collect();
        let clocks = self.clock_summaries();
        let management = self.management_summaries();
        let requirements = self.verdicts_of(&streams, &clocks);
        RunSummary {
            system: self.spec.system.clone(),
            duration_s: self.spec.sim.duration_s.0,
            warmup_s: self.spec.sim.warmup_s.0,
            seed: self.spec.sim.seed,
            trace_level: self.spec.sim.trace_level,
            events: self.time.events_handled,
            states: self.obs.paths().len(),
            status: Verdict::all(requirements.iter().map(|r| r.status)),
            streams,
            clocks,
            cross_domain: self.cross_summaries(),
            ports: self.port_summaries(),
            mipi_channels: self.pipelines.channel_summaries(),
            pipelines: self.pipelines.summaries(|n| self.nodes[n].cpu.is_some()),
            storage_drops: self.total_storage_drops(),
            external_delivered: self.external.delivered,
            external_dropped: self.external.dropped,
            requirements,
            startup: self.startup_summary(),
            services: self.service_summaries(),
            warnings: [
                self.unchecked(),
                self.warnings.clone(),
                self.startup_warnings(),
                mcu::warnings(&management),
                self.processor_warnings(),
            ]
            .concat(),
            management,
            processors: self.processor_summaries(),
        }
    }

    /// Each requirement as the run has met it until now.
    pub(super) fn verdicts(&self) -> Vec<RequirementVerdict> {
        let streams = self.streams.iter().map(|s| self.stream_summary(s));
        self.verdicts_of(&streams.collect::<Vec<_>>(), &self.clock_summaries())
    }

    fn verdicts_of(
        &self,
        streams: &[StreamSummary],
        clocks: &[ClockSummary],
    ) -> Vec<RequirementVerdict> {
        let verdict = |r| self.verdict(r, streams, clocks);
        self.spec.requirements.iter().map(verdict).collect()
    }

    fn unchecked(&self) -> Vec<String> {
        let warning = (!self.spec.checked).then(|| sysml_ir::checked::WARNING.into());
        warning.into_iter().collect()
    }

    fn stream_summary(&self, s: &StreamRt) -> StreamSummary {
        let mut sorted = s.latencies_ns.clone();
        sorted.sort_unstable();
        let pct = |p: f64| -> Option<f64> {
            let i = (sorted.len().checked_sub(1)? as f64 * p).round() as usize;
            Some(sorted[i] as f64 * 1e-9)
        };
        let sp = &self.spec.streams[s.spec_ix];
        StreamSummary {
            multicast_group: s
                .mcast
                .map(|(g, _)| self.multicast.groups[g as usize].name.clone()),
            e2e_mean_s: mean_s(&s.e2e_latencies_ns),
            e2e_max_s: s.e2e_latencies_ns.iter().max().map(|x| *x as f64 * 1e-9),
            name: s.name.clone(),
            talker: self.nodes[s.talker].name.clone(),
            listener: self.nodes[s.listener].name.clone(),
            criticality: sp.criticality.clone(),
            path: self.route_paths(s.route),
            frames_released: s.released_counted,
            frame_span_max_s: (s.max_span_ns > 0).then_some(s.max_span_ns as f64 * 1e-9),
            frames_delivered: s.delivered,
            frames_lost: s.lost,
            deadline_s: sp.deadline_s.map(|x| x.0),
            deadline_misses: s.deadline_misses + self.overdue(s),
            in_flight_at_end: self.counted_in_flight(s).count() as u64,
            latency_min_s: pct(0.0),
            latency_mean_s: mean_s(&sorted),
            latency_p99_s: pct(0.99),
            latency_max_s: pct(1.0),
        }
    }

    /// Frames released after the warm-up that have not arrived.
    fn counted_in_flight<'a>(&self, s: &'a StreamRt) -> impl Iterator<Item = &'a FrameTrack> {
        let from = self.obs.stats_from_ns;
        s.frames.values().filter(move |f| f.release_t >= from)
    }

    /// Undelivered frames already older than their deadline: they count as misses.
    fn overdue(&self, s: &StreamRt) -> u64 {
        let Some(deadline) = s.deadline_ns else {
            return 0;
        };
        let last = |f: &FrameTrack| {
            let released = f.group_release.iter().copied().filter(|t| *t != u64::MAX);
            released.max().unwrap_or(f.release_t)
        };
        self.counted_in_flight(s)
            .filter(|f| self.time.now_ns.saturating_sub(last(f)) > deadline)
            .count() as u64
    }

    fn port_summaries(&self) -> Vec<PortSummary> {
        let end = self.time.end_ns;
        self.ports
            .iter()
            .enumerate()
            .map(|(pi, p)| PortSummary {
                pdelay: self.nodes[p.node]
                    .pdelay
                    .iter()
                    .find(|d| d.port == pi)
                    .map(|d| PortPdelaySummary {
                        requests: d.seq,
                        mean_link_delay_s: d.mld_ns * 1e-9,
                        neighbor_rate_ratio: d.nrr,
                        lost: d.lost,
                        as_capable: d.capable(d.domain),
                    }),
                path: p.path.clone(),
                speed_bps: p.speed_bps,
                utilization: p.busy_ns as f64 / end.max(1) as f64,
                tx_frames: p.tx_frames,
                queues: (0..8)
                    .filter_map(|qi| {
                        let ids = &p.ids[qi];
                        let (_, max) = self.obs.extremes(ids.occupancy).unwrap_or((0.0, 0.0));
                        let drops = self.obs.get(ids.drops) as u64;
                        let frames = p.tx_frames_q[qi];
                        (max > 0.0 || drops > 0 || frames > 0).then(|| QueueSummary {
                            path: format!("{}.queues[{qi}]", p.path),
                            max_occupancy_b: max,
                            frames,
                            drops,
                        })
                    })
                    .collect(),
            })
            .collect()
    }

    fn verdict(
        &self,
        requirement: &RequirementSpec,
        streams: &[StreamSummary],
        clocks: &[ClockSummary],
    ) -> RequirementVerdict {
        match requirement {
            RequirementSpec::SyncAccuracy {
                id,
                max_offset_s,
                settle_time_s,
                domain,
            } => self.sync_verdict(id, *max_offset_s, *settle_time_s, *domain, clocks),
            RequirementSpec::StreamDeadline {
                id,
                max_loss_ratio,
                streams: covered,
                ..
            } => self.deadline_verdict(id, *max_loss_ratio, covered, streams),
        }
    }

    /// How often the offset of a synchronized clock was measured after the settle time.
    fn offset_samples(&self, domain: usize) -> u64 {
        (self.nodes.iter())
            .map(|n| &n.domains[domain])
            .filter(|n| !n.is_gm && n.member)
            .map(|n| n.offset_samples_after_settle)
            .sum()
    }

    fn sync_verdict(
        &self,
        id: &str,
        max_offset_s: Seconds,
        settle_time_s: Seconds,
        domain: usize,
        clocks: &[ClockSummary],
    ) -> RequirementVerdict {
        let several = !self.spec.other_domains.is_empty();
        let name = several.then(|| self.spec.domain(domain).name.clone());
        let follows = |c: &&ClockSummary| c.domain == name && !c.is_grandmaster && c.gptp_member;
        let followers: Vec<_> = clocks.iter().filter(follows).collect();
        let worst = followers
            .iter()
            .map(|c| (c.max_abs_offset_after_settle_s, c.node.as_str()))
            .max_by(|a, b| a.0.total_cmp(&b.0));
        let (m, who) = worst.unwrap_or_default();
        // A slave that never synchronized cannot meet the requirement, whatever
        // its sampled offset happens to be.
        let never: Vec<&str> = followers
            .iter()
            .filter(|c| c.last_sync_s.is_none())
            .map(|c| c.node.as_str())
            .collect();
        // No offset sampled after the settle time (the run ends before it, or no
        // clock synchronizes to a grandmaster): nothing shows the requirement met.
        let samples = self.offset_samples(domain);
        let mut measured = match samples {
            0 => format!(
                "not measured: no clock offset sampled after the {settle_time_s} s \
                 settle time (run length {} s)",
                self.spec.sim.duration_s
            ),
            _ => format!(
                "max |offset from GM| after {settle_time_s} s = {:.1} ns ({who}, \
                 {samples} samples)",
                m * 1e9
            ),
        };
        if !never.is_empty() {
            measured += &format!("; never synchronized: {}", never.join(", "));
        }
        let synchronized = self.gptp.domains[domain].gm.is_some() && never.is_empty();
        let status = match samples {
            0 if synchronized || self.time.now_ns < self.time.end_ns => Verdict::Unknown,
            _ => Verdict::of(synchronized && m <= max_offset_s.0),
        };
        let failure = match status {
            Verdict::Pass => None,
            _ => self.sync_failure(domain),
        };
        RequirementVerdict {
            id: id.into(),
            status,
            failure,
            measured,
            limit: format!("{:.1} ns", max_offset_s.as_ns()),
        }
    }

    /// A clock that never synchronized, or else the one that was furthest off.
    fn sync_failure(&self, domain: usize) -> Option<Failure> {
        let clocks = self.nodes.iter().map(|n| &n.domains[domain]);
        let clocks = clocks.filter(|c| !c.is_gm && c.member);
        let worst = clocks.max_by(|a, b| {
            let key = |c: &domains::NodeDomain| (c.syncs == 0, c.max_abs_offset_after_settle);
            let ((a_never, a_off), (b_never, b_off)) = (key(a), key(b));
            a_never.cmp(&b_never).then(a_off.total_cmp(&b_off))
        })?;
        let was_measured = worst.syncs > 0 && worst.offset_samples_after_settle > 0;
        let at = if was_measured {
            worst.worst_offset_ns
        } else {
            self.time.now_ns
        };
        self.failure(worst.ids.as_ref()?.true_off, at)
    }

    /// The first frame of `covered` that was lost or late. A frame still on its way counts at the
    /// end of the run.
    fn deadline_failure(&self, covered: &[usize]) -> Option<Failure> {
        let streams = || self.streams.iter().filter(|s| covered.contains(&s.spec_ix));
        let first = streams()
            .filter_map(|s| s.first_bad)
            .min_by_key(|(t, _)| *t);
        let late = || streams().find(|s| self.overdue(s) > 0 || s.released_counted == 0);
        let (at, id) = first.or_else(|| late().map(|s| (self.time.now_ns, s.id_delivered)))?;
        self.failure(id, at)
    }

    fn failure(&self, id: StateId, at_ns: u64) -> Option<Failure> {
        Some(Failure {
            state: self.obs.paths().get(id as usize)?.clone(),
            at_s: at_ns as f64 * 1e-9,
        })
    }

    fn deadline_verdict(
        &self,
        id: &str,
        max_loss_ratio: f64,
        covered: &[usize],
        streams: &[StreamSummary],
    ) -> RequirementVerdict {
        let mut released = 0u64;
        let (mut lost, mut late) = (0u64, 0u64);
        let mut names = Vec::new();
        for &i in covered {
            let name = &self.spec.streams[i].name;
            if let Some(s) = streams.iter().find(|s| &s.name == name) {
                released += s.frames_released;
                lost += s.frames_lost;
                late += s.deadline_misses;
                names.push(name.clone());
            }
        }
        let ratio = if released > 0 {
            (lost + late) as f64 / released as f64
        } else {
            0.0
        };
        let status = match released {
            0 => Verdict::Unknown,
            _ => Verdict::of(ratio <= max_loss_ratio),
        };
        RequirementVerdict {
            id: id.into(),
            status,
            failure: match status {
                Verdict::Pass => None,
                _ => self.deadline_failure(covered),
            },
            measured: format!(
                "{lost} lost and {late} late of {released} frames ({} %) on {}",
                percent(ratio),
                names.join(", ")
            ),
            limit: format!("{} %", percent(max_loss_ratio)),
        }
    }
}

/// Three digits, so that `0.07 * 100` does not print as 7.000000000000001.
fn percent(ratio: f64) -> f64 {
    let digits = format!("{:.2e}", ratio * 100.0);
    digits.parse().expect("a number just printed")
}

fn mean_s(ns: &[u64]) -> Option<f64> {
    (!ns.is_empty()).then(|| ns.iter().map(|x| *x as f64).sum::<f64>() / ns.len() as f64 * 1e-9)
}
