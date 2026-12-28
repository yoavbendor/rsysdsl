//! Deterministic integer-nanosecond discrete-event network simulator for `asysdsl-net`.

pub(crate) mod domains;
mod engine;
pub(crate) mod lifecycle;
pub(crate) mod mcast;
pub(crate) mod mcu;
pub(crate) mod pipeline;

use crate::spec::{ClockSpec, IpVersion, ServoSettings, ServoState, TraceLevel};
use serde::Serialize;
use sysml_ir::Verdict;

pub use engine::simulate;

/// Ethernet frame sizes (bytes, excl. preamble/IFG) of one UDP datagram after IP fragmentation.
/// Matches `sysml-net::sim::setup::fragment_sizes` byte-for-byte.
pub fn fragment_sizes(payload: u32, ip: IpVersion, mtu: u32, vlan: bool) -> Vec<u32> {
    let l2 = 14 + if vlan { 4 } else { 0 } + 4;
    let (iph, fragh) = match ip {
        IpVersion::Ipv4 => (20, 0),
        IpVersion::Ipv6 => (40, 8),
    };
    let ip_payload = payload + 8; // UDP header
    if iph + ip_payload <= mtu {
        return vec![(l2 + iph + ip_payload).max(64)];
    }
    let per = ((mtu.saturating_sub(iph + fragh)) / 8) * 8;
    if per == 0 {
        return vec![(l2 + iph + fragh + ip_payload).max(64)];
    }
    let mut out = Vec::new();
    let mut left = ip_payload;
    while left > 0 {
        let d = left.min(per);
        out.push((l2 + iph + fragh + d).max(64));
        left -= d;
    }
    out
}

/// SplitMix64 seeded from `(run_seed, entity_path)` so adding a node never reshuffles another.
#[derive(Debug, Clone)]
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn for_path(seed: u64, path: &str) -> Self {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in path.bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        Self(h ^ seed.wrapping_mul(0x9e37_79b9_7f4a_7c15))
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub(crate) fn unit(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64 + 0.5) * (1.0 / (1u64 << 53) as f64)
    }

    pub(crate) fn symmetric(&mut self, bound: f64) -> f64 {
        (2.0 * self.unit() - 1.0) * bound
    }
}

/// Piecewise-linear local oscillator steered by the gPTP servo.
#[derive(Debug, Clone)]
pub(crate) struct Clock {
    pub base_t: u64,
    pub base_l: f64,
    pub drift_ppm: f64,
    pub adj_ppm: f64,
    pub res_ns: f64,
    pub jitter_ns: f64,
}

impl Clock {
    pub(crate) fn from_spec(spec: &ClockSpec, rng: &mut Rng) -> Self {
        let drawn_drift = rng.symmetric(spec.nominal_drift_ppm);
        let drawn_off = rng.symmetric(spec.initial_offset_s);
        Self {
            base_t: 0,
            base_l: spec.start_offset_s.unwrap_or(drawn_off) * 1e9,
            drift_ppm: spec.drift_ppm.unwrap_or(drawn_drift),
            adj_ppm: 0.0,
            res_ns: spec.timestamp_resolution_s * 1e9,
            jitter_ns: spec.timestamp_jitter_s * 1e9,
        }
    }

    pub(crate) fn rate(&self) -> f64 {
        1.0 + (self.drift_ppm + self.adj_ppm) * 1e-6
    }

    pub(crate) fn read(&self, t: u64) -> f64 {
        self.base_l + (t as f64 - self.base_t as f64) * self.rate()
    }

    pub(crate) fn rebase(&mut self, t: u64) {
        self.base_l = self.read(t);
        self.base_t = t;
    }

    pub(crate) fn set_adj(&mut self, t: u64, adj_ppm: f64) {
        self.rebase(t);
        self.adj_ppm = adj_ppm;
    }

    pub(crate) fn step(&mut self, t: u64, delta_ns: f64) {
        self.rebase(t);
        self.base_l += delta_ns;
    }

    pub(crate) fn stamp(&self, t: u64, rng: &mut Rng) -> f64 {
        let l = self.read(t);
        let q = if self.res_ns > 0.0 {
            (l / self.res_ns).floor() * self.res_ns
        } else {
            l
        };
        if self.jitter_ns > 0.0 {
            q + rng.symmetric(self.jitter_ns)
        } else {
            q
        }
    }
}

/// Exact PI servo state machine mirroring `sysml-net`'s `ServoLoop` / `ServoState`.
#[derive(Debug, Clone)]
pub(crate) struct Servo {
    pub settings: ServoSettings,
    pub state: ServoState,
    pub integral_ppm: f64,
    pub offset_removed: f64,
    pub consecutive_in_lock: u32,
    pub last_sync_t: Option<u64>,
}

impl Servo {
    pub(crate) fn new(settings: ServoSettings) -> Self {
        Self {
            settings,
            state: ServoState::Unlocked,
            integral_ppm: 0.0,
            offset_removed: 0.0,
            consecutive_in_lock: 0,
            last_sync_t: None,
        }
    }

    fn limit(v: f64, bound: f64) -> f64 {
        v.clamp(-bound, bound)
    }

    pub(crate) fn on_sync(&mut self, now: u64, offset_s: f64, rate_ratio: f64) {
        let interval_s = self
            .last_sync_t
            .replace(now)
            .map_or(0.0, |prev| now.saturating_sub(prev) as f64 * 1e-9);
        match self.state {
            ServoState::Unlocked => {
                self.offset_removed = 1.0;
                self.integral_ppm =
                    Self::limit((rate_ratio - 1.0) * 1e6, self.settings.freq_clamp_ppm);
                self.consecutive_in_lock = 0;
                self.state = ServoState::Locking;
            }
            ServoState::Locking | ServoState::Locked | ServoState::Holdover => {
                let in_lock = offset_s.abs() <= self.settings.lock_threshold_s;
                if offset_s.abs() > self.settings.step_threshold_s {
                    self.offset_removed = 1.0;
                    self.integral_ppm =
                        Self::limit((rate_ratio - 1.0) * 1e6, self.settings.freq_clamp_ppm);
                    self.consecutive_in_lock = 0;
                } else {
                    if interval_s > 0.0 {
                        let slope_ppm = (offset_s / interval_s) * 1e6;
                        let delta = Self::limit(
                            -self.settings.ki * slope_ppm,
                            self.settings.max_freq_step_ppm,
                        );
                        self.integral_ppm =
                            Self::limit(self.integral_ppm + delta, self.settings.freq_clamp_ppm);
                    }
                    self.offset_removed = self.settings.kp;
                    if in_lock {
                        self.consecutive_in_lock += 1;
                    } else {
                        self.consecutive_in_lock = 0;
                    }
                }
                if self.state == ServoState::Locked {
                    self.state = if in_lock {
                        ServoState::Locked
                    } else {
                        ServoState::Locking
                    };
                } else if in_lock && self.consecutive_in_lock >= self.settings.lock_count {
                    self.state = ServoState::Locked;
                } else {
                    self.state = ServoState::Locking;
                }
            }
        }
    }

    pub(crate) fn on_timeout(&mut self) {
        if matches!(self.state, ServoState::Locking | ServoState::Locked) {
            self.consecutive_in_lock = 0;
            self.state = ServoState::Holdover;
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct StreamSummary {
    pub name: String,
    pub talker: String,
    pub listener: String,
    pub path: Vec<String>,
    pub frames_released: u64,
    pub frames_delivered: u64,
    pub frames_lost: u64,
    pub deadline_s: Option<f64>,
    pub deadline_misses: u64,
    pub latency_min_s: Option<f64>,
    pub latency_mean_s: Option<f64>,
    pub latency_p99_s: Option<f64>,
    pub latency_max_s: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub multicast_group: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClockSummary {
    pub node: String,
    pub is_grandmaster: bool,
    pub gptp_member: bool,
    pub drift_ppm: f64,
    pub servo_state: String,
    pub syncs_received: u64,
    pub last_sync_s: Option<f64>,
    pub max_abs_offset_after_settle_s: f64,
    pub mean_link_delay_s: Option<f64>,
    pub neighbor_rate_ratio: Option<f64>,
    pub pdelay_lost: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct QueueSummary {
    pub path: String,
    pub max_occupancy_b: f64,
    pub frames: u64,
    pub drops: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PortPdelaySummary {
    pub mean_link_delay_s: f64,
    pub neighbor_rate_ratio: f64,
    pub as_capable: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PortSummary {
    pub path: String,
    pub speed_bps: f64,
    pub utilization: f64,
    pub tx_frames: u64,
    pub queues: Vec<QueueSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pdelay: Option<PortPdelaySummary>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CrossDomainSummary {
    pub node: String,
    pub from: String,
    pub to: String,
    pub samples: u64,
    pub max_abs_error_after_settle_s: f64,
    pub last_error_s: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ManagementTaskSummary {
    pub kind: String,
    pub done: u64,
    pub dropped: u64,
    pub cpu_s: f64,
    pub wait_mean_s: f64,
    pub wait_max_s: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ManagementSummary {
    pub path: String,
    pub node: String,
    pub utilization: f64,
    pub expected_load: f64,
    pub max_queue: usize,
    pub dropped: u64,
    pub sync_residence_max_s: f64,
    pub pdelay_turnaround_max_s: f64,
    pub reboots: u32,
    pub down_s: f64,
    pub tasks: Vec<ManagementTaskSummary>,
}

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
    pub mean_processing_s: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct StartupSummary {
    pub node: String,
    pub power_on_s: f64,
    pub ready_at_s: f64,
    pub early_drops: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ServiceSummary {
    pub name: String,
    pub service_id: u16,
    pub provider: String,
    pub subscribers: usize,
    pub offers_sent: u64,
    pub subscriptions_active: usize,
    pub discovery_latency_s: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Failure {
    pub state: String,
    pub at_s: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RequirementVerdict {
    pub id: String,
    pub status: Verdict,
    pub measured: String,
    pub limit: String,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cross_domain: Vec<CrossDomainSummary>,
    pub ports: Vec<PortSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub management: Vec<ManagementSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mipi_channels: Vec<MipiChannelSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pipelines: Vec<PipelineSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub startup: Vec<StartupSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<ServiceSummary>,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub multicast_replicated: u64,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub multicast_dropped: u64,
    pub requirements: Vec<RequirementVerdict>,
    pub status: Verdict,
    pub warnings: Vec<String>,
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}
