//! What a run comes to: the numbers for each stream, clock, queue and port.

use super::*;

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
    pub pass: bool,
    pub measured: String,
    pub limit: String,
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
    pub pass: bool,
    pub warnings: Vec<String>,
}

impl NetSim {
    pub(super) fn on_sample(&mut self, now: u64, q: &mut EventQueue<Ev>) {
        if self.any_wander {
            self.wander(now);
        }
        for d in 0..self.domains.len() {
            if self.domains[d].gm.is_none() {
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
        q.schedule(SimTimeNs(now + self.sample_ns), Ev::Sample);
    }

    pub(super) fn summary(&mut self) -> RunSummary {
        let end = self.duration_ns;
        let mut streams = Vec::new();
        for s in &self.streams {
            let mut l = s.latencies_ns.clone();
            l.sort_unstable();
            let pct = |p: f64| -> Option<f64> {
                if l.is_empty() {
                    None
                } else {
                    let i = ((l.len() as f64 - 1.0) * p).round() as usize;
                    Some(l[i] as f64 * 1e-9)
                }
            };
            let in_flight = s
                .frames
                .values()
                .filter(|f| f.release_t >= self.obs.stats_from_ns)
                .count() as u64;
            let mut misses = s.deadline_misses;
            if let Some(dl) = s.deadline_ns {
                // Undelivered frames already older than their deadline count as misses.
                misses += s
                    .frames
                    .values()
                    .filter(|f| {
                        let last = f
                            .group_release
                            .iter()
                            .copied()
                            .filter(|t| *t != u64::MAX)
                            .max()
                            .unwrap_or(f.release_t);
                        f.release_t >= self.obs.stats_from_ns && end - last > dl
                    })
                    .count() as u64;
            }
            let e2e_mean_s = (!s.e2e_latencies_ns.is_empty()).then(|| {
                s.e2e_latencies_ns.iter().map(|x| *x as f64).sum::<f64>()
                    / s.e2e_latencies_ns.len() as f64
                    * 1e-9
            });
            let e2e_max_s = s
                .e2e_latencies_ns
                .iter()
                .copied()
                .max()
                .map(|x| x as f64 * 1e-9);
            let sp = &self.spec.streams.iter().find(|x| x.name == s.name).unwrap();
            streams.push(StreamSummary {
                multicast_group: s.mcast.map(|(g, _)| self.mcast[g as usize].name.clone()),
                e2e_mean_s,
                e2e_max_s,
                name: s.name.clone(),
                talker: self.nodes[s.talker].name.clone(),
                listener: self.nodes[s.listener].name.clone(),
                criticality: sp.criticality.clone(),
                path: self.route_paths(s.route),
                frames_released: s.released_counted,
                frame_span_max_s: (s.max_span_ns > 0).then_some(s.max_span_ns as f64 * 1e-9),
                frames_delivered: s.delivered,
                frames_lost: s.lost,
                deadline_s: sp.deadline_s,
                deadline_misses: misses,
                in_flight_at_end: in_flight,
                latency_min_s: pct(0.0),
                latency_mean_s: (!l.is_empty())
                    .then(|| l.iter().map(|x| *x as f64).sum::<f64>() / l.len() as f64 * 1e-9),
                latency_p99_s: pct(0.99),
                latency_max_s: pct(1.0),
            });
        }
        let clocks = self.clock_summaries();
        let management = self.management_summaries();
        let ports = self
            .ports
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
            .collect::<Vec<_>>();
        let mut reqs = Vec::new();
        for r in &self.spec.requirements {
            match r {
                RequirementSpec::SyncAccuracy {
                    id,
                    max_offset_s,
                    settle_time_s,
                    domain,
                } => {
                    let several = !self.spec.other_domains.is_empty();
                    let name = several.then(|| self.spec.domain(*domain).name.clone());
                    let clocks: Vec<_> = clocks.iter().filter(|c| c.domain == name).collect();
                    let worst = clocks
                        .iter()
                        .filter(|c| !c.is_grandmaster && c.gptp_member)
                        .max_by(|a, b| {
                            a.max_abs_offset_after_settle_s
                                .total_cmp(&b.max_abs_offset_after_settle_s)
                        });
                    let (m, who) = worst
                        .map(|c| (c.max_abs_offset_after_settle_s, c.node.clone()))
                        .unwrap_or((0.0, String::new()));
                    // A slave that never synchronized cannot meet the requirement, whatever
                    // its sampled offset happens to be.
                    let never: Vec<&str> = clocks
                        .iter()
                        .filter(|c| !c.is_grandmaster && c.gptp_member && c.last_sync_s.is_none())
                        .map(|c| c.node.as_str())
                        .collect();
                    // No offset sampled after the settle time (the run ends before it, or no
                    // clock synchronizes to a grandmaster): nothing shows the requirement met.
                    let samples: u64 = self
                        .nodes
                        .iter()
                        .map(|n| &n.domains[*domain])
                        .filter(|n| !n.is_gm && n.member)
                        .map(|n| n.offset_samples_after_settle)
                        .sum();
                    let mut measured = if samples == 0 {
                        format!(
                            "not measured: no clock offset sampled after the {settle_time_s} s \
                             settle time (run length {} s)",
                            self.spec.sim.duration_s
                        )
                    } else {
                        format!(
                            "max |offset from GM| after {settle_time_s} s = {:.1} ns ({who}, \
                             {samples} samples)",
                            m * 1e9
                        )
                    };
                    if !never.is_empty() {
                        measured += &format!("; never synchronized: {}", never.join(", "));
                    }
                    reqs.push(RequirementVerdict {
                        id: id.clone(),
                        pass: self.domains[*domain].gm.is_some()
                            && samples > 0
                            && m <= *max_offset_s
                            && never.is_empty(),
                        measured,
                        limit: format!("{:.1} ns", max_offset_s * 1e9),
                    });
                }
                RequirementSpec::StreamDeadline {
                    id,
                    max_loss_ratio,
                    streams: covered,
                    ..
                } => {
                    let mut released = 0u64;
                    let mut bad = 0u64;
                    let mut names = Vec::new();
                    for &i in covered {
                        let name = &self.spec.streams[i].name;
                        if let Some(s) = streams.iter().find(|s| &s.name == name) {
                            released += s.frames_released;
                            bad += s.frames_lost + s.deadline_misses;
                            names.push(name.clone());
                        }
                    }
                    let ratio = if released > 0 {
                        bad as f64 / released as f64
                    } else {
                        0.0
                    };
                    reqs.push(RequirementVerdict {
                        id: id.clone(),
                        pass: released > 0 && ratio <= *max_loss_ratio,
                        measured: format!(
                            "{bad} of {released} frames late or lost ({}) on {}",
                            ratio,
                            names.join(", ")
                        ),
                        limit: format!("{max_loss_ratio}"),
                    });
                }
            }
        }
        RunSummary {
            system: self.spec.system.clone(),
            duration_s: self.spec.sim.duration_s,
            warmup_s: self.spec.sim.warmup_s,
            seed: self.spec.sim.seed,
            trace_level: self.spec.sim.trace_level,
            events: self.events_handled,
            states: self.obs.paths().len(),
            pass: reqs.iter().all(|r| r.pass),
            streams,
            clocks,
            cross_domain: self.cross_summaries(),
            ports,
            mipi_channels: self.mipi_summaries(),
            pipelines: self.pipeline_summaries(),
            storage_drops: self.total_storage_drops(),
            external_delivered: self.external_delivered,
            external_dropped: self.external_dropped,
            requirements: reqs,
            warnings: [self.warnings.clone(), mcu::warnings(&management)].concat(),
            management,
        }
    }
}
