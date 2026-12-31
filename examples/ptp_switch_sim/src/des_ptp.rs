//! Pure-Rust nanosecond DES runner for IEEE 802.1AS (gPTP) & strict-priority egress QoS
//! scenarios on `sysml-sim::des`.
//!
//! Parameters come from the `ptp-switch` SysML v2 model (`GrandmasterClock`,
//! `PtpHighPrioritySwitch`, `PtpBestEffortSwitch`, `SinkStation`, `HighPrioSensor`,
//! `BestEffortNodeA`, `BestEffortNodeB`, `FastEthernetPtpLink`) and `SysmlStdTiming`
//! (`serialization_delay_s`).
//!
//! Numerical cross-validation oracle: `yoavbendor/syncsim` `baselines/gptp-spike.json` and
//! `baselines/qos-test.json` (zero runtime dependency on Docker or ns-3).

use std::collections::VecDeque;

use ptp_switch::ptp_switch_model::{
    BestEffortNodeA, BestEffortNodeB, CongestedPeakOffsetRequirement, CoreTimeAwareSwitch,
    FastEthernetPtpLink, GrandmasterClock, HighPrioSensor, PtpBestEffortSwitch,
    PtpHighPrioritySwitch, SinkStation, SteadyStateSyncRequirement, ZeroPtpFrameDropsRequirement,
};
use serde_json::json;
use sysml_ir::{Quantity, Verdict, VerificationReport, VerificationVerdict};
use sysml_sim::des::{run_des, DesScenario, EventQueue, SimTimeNs};
use sysml_sim::{Monitor, RegisteredScenario, ScenarioOutcome};
use sysml_std::prelude::serialization_delay_s;

use crate::MODEL_NAME;

pub const GPTP_SPIKE_SCENARIO: &str = "ptp_gptp_spike";
pub const QOS_PROTECTED_SCENARIO: &str = "ptp_qos_protected";
pub const QOS_UNPROTECTED_SCENARIO: &str = "ptp_qos_unprotected";

// Clean-room PI clock servo constants (matching syncsim/ns3/gptp/gptp.h).
const K_PHASE_GAIN: f64 = 0.7;
const K_INTEGRAL_GAIN: f64 = 0.4;
const K_FREQ_CLAMP_PPM: f64 = 500.0;
const K_MAX_FREQ_STEP_PPM: f64 = 50.0;
const K_MISSED_SYNC_FACTOR: f64 = 1.5;

/// gPTP Sync frame wire size [bytes] (44 B gPTP + 14 B Ethernet header).
const PTP_SYNC_BYTES: f64 = 58.0;
/// Data-plane UDP/IPv4/Eth frame size [bytes] (matches `qos-test.yaml` `payload_bytes: 946`).
const DATA_FRAME_BYTES: f64 = 946.0;

/// Deterministic SplitMix64 PRNG (zero external deps) for exponential background traffic gaps.
#[derive(Debug, Clone)]
struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Uniform float in `(0, 1)`.
    fn next_open01(&mut self) -> f64 {
        let u = (self.next_u64() >> 11) as f64 * (1.0 / ((1u64 << 53) as f64));
        u.clamp(1e-12, 1.0 - 1e-12)
    }

    /// Exponential inter-arrival delay [ns] with mean `mean_ns`.
    fn next_exp_ns(&mut self, mean_ns: f64) -> u64 {
        let v = -mean_ns * sysml_sim::math::ln(self.next_open01());
        (v.round() as u64).max(1)
    }
}

/// Steerable local oscillator with hardened PI gPTP servo.
#[derive(Debug, Clone)]
pub struct SteerableClock {
    pub name: &'static str,
    pub natural_drift_ppm: f64,
    pub freq_integral_ppm: f64,
    last_update_ns: SimTimeNs,
    local_time_ns: f64,
    last_sync_ns: Option<SimTimeNs>,
    nominal_interval_s: f64,
    pub last_offset_s: f64,
    pub peak_abs_offset_s: f64,
    pub sync_samples: u64,
}

impl SteerableClock {
    pub fn new(name: &'static str, natural_drift_ppm: f64) -> Self {
        Self {
            name,
            natural_drift_ppm,
            freq_integral_ppm: 0.0,
            last_update_ns: SimTimeNs::ZERO,
            local_time_ns: 0.0,
            last_sync_ns: None,
            nominal_interval_s: 0.0,
            last_offset_s: 0.0,
            peak_abs_offset_s: 0.0,
            sync_samples: 0,
        }
    }

    /// Advance and read local clock time [ns] at true simulation time `now`.
    pub fn read_ns(&mut self, now: SimTimeNs) -> f64 {
        let dt_ns = now.as_ns().saturating_sub(self.last_update_ns.as_ns()) as f64;
        let eff_ppm = self.natural_drift_ppm + self.freq_integral_ppm;
        self.local_time_ns += dt_ns * (1.0 + eff_ppm * 1e-6);
        self.last_update_ns = now;
        self.local_time_ns
    }

    /// Process a received gPTP Sync carrying `reconstructed_gm_time_ns` at true time `now`.
    pub fn on_sync(&mut self, now: SimTimeNs, reconstructed_gm_time_ns: f64) -> f64 {
        let recv_local_ns = self.read_ns(now);
        let offset_s = (recv_local_ns - reconstructed_gm_time_ns) * 1e-9;

        self.last_offset_s = offset_s;
        self.peak_abs_offset_s = self.peak_abs_offset_s.max(offset_s.abs());
        self.sync_samples += 1;

        let elapsed = self
            .last_sync_ns
            .map(|prev| now.as_ns().saturating_sub(prev.as_ns()) as f64 * 1e-9)
            .unwrap_or(0.0);

        let mut anomalous = false;
        if self.last_sync_ns.is_some() && elapsed > 0.0 {
            if self.nominal_interval_s <= 0.0 || elapsed < self.nominal_interval_s {
                self.nominal_interval_s = elapsed;
            }
            anomalous = elapsed > K_MISSED_SYNC_FACTOR * self.nominal_interval_s;
        }

        if self.last_sync_ns.is_some() && !anomalous && self.nominal_interval_s > 0.0 {
            let implied_ppm = (offset_s / self.nominal_interval_s) * 1e6;
            let step =
                (-K_INTEGRAL_GAIN * implied_ppm).clamp(-K_MAX_FREQ_STEP_PPM, K_MAX_FREQ_STEP_PPM);
            self.freq_integral_ppm =
                (self.freq_integral_ppm + step).clamp(-K_FREQ_CLAMP_PPM, K_FREQ_CLAMP_PPM);
        }

        // Damped proportional phase correction.
        self.local_time_ns -= K_PHASE_GAIN * offset_s * 1e9;
        self.last_sync_ns = Some(now);
        offset_s
    }
}

#[derive(Debug, Clone, Copy)]
struct QueuedFrame {
    enqueued_at: SimTimeNs,
    bytes: f64,
    class: usize,
    /// `Some(origin_gm_ns)` for gPTP Sync frames; `None` for background data frames.
    ptp_origin_gm_ns: Option<f64>,
}

/// Two-class strict-priority switch egress port (`q0` high priority, `q1` best effort).
#[derive(Debug, Clone)]
pub struct StrictPriorityPort {
    pub capacity: usize,
    pub untagged_class: usize,
    pub bit_rate_hz: f64,
    pub prop_delay_ns: u64,
    queues: [VecDeque<QueuedFrame>; 2],
    tx_busy: bool,
    pub enqueued: [u64; 2],
    pub dequeued: [u64; 2],
    pub dropped: [u64; 2],
    pub ptp_enqueued: u64,
    pub ptp_dropped: u64,
    pub max_sojourn_ns: [u64; 2],
}

impl StrictPriorityPort {
    pub fn new(
        capacity: usize,
        untagged_class: usize,
        bit_rate_hz: f64,
        prop_delay_ns: u64,
    ) -> Self {
        Self {
            capacity,
            untagged_class: untagged_class.min(1),
            bit_rate_hz,
            prop_delay_ns,
            queues: [VecDeque::new(), VecDeque::new()],
            tx_busy: false,
            enqueued: [0; 2],
            dequeued: [0; 2],
            dropped: [0; 2],
            ptp_enqueued: 0,
            ptp_dropped: 0,
            max_sojourn_ns: [0; 2],
        }
    }

    fn ser_ns(&self, bytes: f64) -> u64 {
        (serialization_delay_s(bytes, self.bit_rate_hz) * 1e9).round() as u64
    }

    /// Submit a frame at `now`. Returns `Some((tx_done_ns, frame))` if wire transmission
    /// starts immediately; otherwise enqueues or drops.
    fn submit(&mut self, now: SimTimeNs, frame: QueuedFrame) -> Option<(SimTimeNs, QueuedFrame)> {
        let cls = frame.class.min(1);
        let is_ptp = frame.ptp_origin_gm_ns.is_some();

        if !self.tx_busy && self.queues[0].is_empty() && self.queues[1].is_empty() {
            self.tx_busy = true;
            self.enqueued[cls] += 1;
            self.dequeued[cls] += 1;
            if is_ptp {
                self.ptp_enqueued += 1;
            }
            let done = now.saturating_add_ns(self.ser_ns(frame.bytes));
            return Some((done, frame));
        }

        if self.queues[cls].len() < self.capacity {
            self.queues[cls].push_back(frame);
            self.enqueued[cls] += 1;
            if is_ptp {
                self.ptp_enqueued += 1;
            }
        } else {
            self.dropped[cls] += 1;
            if is_ptp {
                self.ptp_dropped += 1;
            }
        }
        None
    }

    /// Called when the current frame finishes serializing at `now`.
    /// Strict priority: serves `q0` before `q1`.
    fn on_tx_complete(&mut self, now: SimTimeNs) -> Option<(SimTimeNs, QueuedFrame)> {
        let next = self.queues[0]
            .pop_front()
            .or_else(|| self.queues[1].pop_front());
        match next {
            Some(frame) => {
                let cls = frame.class.min(1);
                self.dequeued[cls] += 1;
                let sojourn = now.as_ns().saturating_sub(frame.enqueued_at.as_ns());
                self.max_sojourn_ns[cls] = self.max_sojourn_ns[cls].max(sojourn);
                let done = now.saturating_add_ns(self.ser_ns(frame.bytes));
                Some((done, frame))
            }
            None => {
                self.tx_busy = false;
                None
            }
        }
    }
}

/// Scenario configuration selecting topology, QoS policy, and background contention.
#[derive(Debug, Clone)]
pub struct PtpDesConfig {
    pub duration_s: u64,
    pub sync_interval_ns: u64,
    pub link_rate_hz: f64,
    pub link_prop_delay_ns: u64,
    pub queue_capacity: usize,
    pub untagged_class: usize,
    pub bridge_drift_ppm: f64,
    /// Client `(name, drift_ppm)`; index 0 is the primary monitored sink (`sink` or `client1`).
    pub clients: Vec<(&'static str, f64)>,
    /// Enable 3 oversubscribed flows (~142 Mbps into 100 Mbps) targeting client 0 at `t = 1 s`.
    pub enable_qos_contention: bool,
    pub contention_mean_gap_ns: f64,
    pub contention_start_ns: u64,
}

impl PtpDesConfig {
    /// Mirrors `syncsim/ns3/sim/scenarios/gptp-spike.yaml`:
    /// `gm -> sw(80ppm) -> {client1(200ppm), client2(-350ppm)}`, 20 s, no contention.
    pub fn gptp_spike() -> Self {
        let gm = GrandmasterClock::default();
        let link = FastEthernetPtpLink::default();
        Self {
            duration_s: 20,
            sync_interval_ns: (gm.sync_interval.value() * 1e9).round() as u64,
            link_rate_hz: link.symbol_rate.value(),
            link_prop_delay_ns: (link.propagation_delay.value() * 1e9).round() as u64,
            queue_capacity: 64,
            untagged_class: 0,
            bridge_drift_ppm: 80.0,
            clients: vec![("client1", 200.0), ("client2", -350.0)],
            enable_qos_contention: false,
            contention_mean_gap_ns: 160_000.0,
            contention_start_ns: 1_000_000_000,
        }
    }

    /// Mirrors `syncsim/ns3/sim/scenarios/qos-test.yaml` using `ptp-switch` model defaults.
    pub fn qos_contention(untagged_class: usize) -> Self {
        let gm = GrandmasterClock::default();
        let sw_base = CoreTimeAwareSwitch::default();
        let link = FastEthernetPtpLink::default();
        let sink = SinkStation::default();
        let hi = HighPrioSensor::default();
        let be_a = BestEffortNodeA::default();
        let be_b = BestEffortNodeB::default();

        Self {
            duration_s: 20,
            sync_interval_ns: (gm.sync_interval.value() * 1e9).round() as u64,
            link_rate_hz: link.symbol_rate.value(),
            link_prop_delay_ns: (link.propagation_delay.value() * 1e9).round() as u64,
            queue_capacity: sw_base.queue_capacity as usize,
            untagged_class,
            bridge_drift_ppm: sw_base.oscillator_drift_ppm,
            clients: vec![
                ("sink", sink.oscillator_drift_ppm),
                ("cHi", hi.oscillator_drift_ppm),
                ("cBe1", be_a.oscillator_drift_ppm),
                ("cBe2", be_b.oscillator_drift_ppm),
            ],
            enable_qos_contention: true,
            contention_mean_gap_ns: 160_000.0,
            contention_start_ns: 1_000_000_000,
        }
    }

    pub fn qos_protected() -> Self {
        let sw = PtpHighPrioritySwitch::default();
        Self::qos_contention(sw.untagged_priority_class as usize)
    }

    pub fn qos_unprotected() -> Self {
        let sw = PtpBestEffortSwitch::default();
        Self::qos_contention(sw.untagged_priority_class as usize)
    }
}

#[derive(Debug, Clone, Copy)]
pub enum PtpEvent {
    /// Grandmaster emits a periodic gPTP Sync.
    GmSyncTick,
    /// Bridge receives Sync from GM (after GM->Bridge propagation delay).
    BridgeRxSync { origin_gm_ns: f64 },
    /// Congested egress port (`swCore -> client[0]`) finishes serializing a frame.
    CongestedPortTxDone { ptp_origin_gm_ns: Option<f64> },
    /// Client `idx` receives Sync (SFD-equivalent arrival time).
    ClientRxSync {
        client_idx: usize,
        reconstructed_gm_ns: f64,
    },
    /// Background UDP flow source `src_idx` (`0` = class 0 `cHi`, `1`/`2` = class 1 `cBe1`/`cBe2`).
    BgTrafficSend { src_idx: usize },
}

/// Pure-Rust DES scenario for gPTP convergence and strict-priority QoS contention.
pub struct PtpNetworkScenario {
    name: String,
    cfg: PtpDesConfig,
    pub bridge_clock: SteerableClock,
    pub client_clocks: Vec<SteerableClock>,
    pub congested_egress: StrictPriorityPort,
    rng: SplitMix64,
}

impl PtpNetworkScenario {
    pub fn new(name: impl Into<String>, cfg: PtpDesConfig) -> Self {
        let bridge_clock = SteerableClock::new("swCore", cfg.bridge_drift_ppm);
        let client_clocks = cfg
            .clients
            .iter()
            .map(|&(n, drift)| SteerableClock::new(n, drift))
            .collect();
        let congested_egress = StrictPriorityPort::new(
            cfg.queue_capacity,
            cfg.untagged_class,
            cfg.link_rate_hz,
            cfg.link_prop_delay_ns,
        );
        Self {
            name: name.into(),
            cfg,
            bridge_clock,
            client_clocks,
            congested_egress,
            rng: SplitMix64::new(1),
        }
    }

    pub fn max_final_abs_offset_s(&self) -> f64 {
        let mut max_off = self.bridge_clock.last_offset_s.abs();
        for c in &self.client_clocks {
            max_off = max_off.max(c.last_offset_s.abs());
        }
        max_off
    }

    pub fn sink_peak_offset_s(&self) -> f64 {
        self.client_clocks[0].peak_abs_offset_s
    }

    fn ptp_001(&self) -> SteadyStateSyncRequirement {
        SteadyStateSyncRequirement {
            actual_final_offset_s: Quantity::seconds(self.max_final_abs_offset_s()),
            ..Default::default()
        }
    }

    fn ptp_002(&self) -> CongestedPeakOffsetRequirement {
        CongestedPeakOffsetRequirement {
            actual_peak_offset_s: Quantity::seconds(self.sink_peak_offset_s()),
            ..Default::default()
        }
    }

    fn ptp_003(&self) -> ZeroPtpFrameDropsRequirement {
        ZeroPtpFrameDropsRequirement {
            actual_ptp_drops: self.congested_egress.ptp_dropped as f64,
            ..Default::default()
        }
    }
}

impl DesScenario for PtpNetworkScenario {
    type Event = PtpEvent;

    fn name(&self) -> &str {
        &self.name
    }

    fn duration_ns(&self) -> SimTimeNs {
        SimTimeNs::from_s(self.cfg.duration_s)
    }

    fn sample_interval_ns(&self) -> Option<u64> {
        // Sample at the Sync cadence (125 ms) -> 161 compact trace samples for a 20 s run.
        Some(self.cfg.sync_interval_ns)
    }

    fn initialize(&mut self, queue: &mut EventQueue<Self::Event>) {
        // Start gPTP Syncs at t = sync_interval (125 ms), matching syncsim's 159 samples over 20 s.
        queue.schedule(SimTimeNs(self.cfg.sync_interval_ns), PtpEvent::GmSyncTick);

        if self.cfg.enable_qos_contention {
            let start = SimTimeNs(self.cfg.contention_start_ns);
            for src_idx in 0..3 {
                let jitter = self.rng.next_exp_ns(self.cfg.contention_mean_gap_ns);
                queue.schedule_after(start, jitter, PtpEvent::BgTrafficSend { src_idx });
            }
        }
    }

    fn handle_event(
        &mut self,
        now: SimTimeNs,
        event: Self::Event,
        queue: &mut EventQueue<Self::Event>,
    ) {
        match event {
            PtpEvent::GmSyncTick => {
                // GM is drift-free: origin timestamp == true simulation time.
                let origin_gm_ns = now.as_ns() as f64;
                queue.schedule_after(
                    now,
                    self.cfg.link_prop_delay_ns,
                    PtpEvent::BridgeRxSync { origin_gm_ns },
                );
                let next = now.saturating_add_ns(self.cfg.sync_interval_ns);
                if next < self.duration_ns() {
                    queue.schedule(next, PtpEvent::GmSyncTick);
                }
            }
            PtpEvent::BridgeRxSync { origin_gm_ns } => {
                // Bridge reconstructs GM time at ingress (known peer propagation delay).
                let gm_at_bridge_ns = origin_gm_ns + self.cfg.link_prop_delay_ns as f64;

                // Relay downstream to client[0] through the congested strict-priority egress port.
                let ptp_frame = QueuedFrame {
                    enqueued_at: now,
                    bytes: PTP_SYNC_BYTES,
                    class: self.congested_egress.untagged_class,
                    ptp_origin_gm_ns: Some(gm_at_bridge_ns),
                };
                if let Some((done_ns, f)) = self.congested_egress.submit(now, ptp_frame) {
                    queue.schedule(
                        done_ns,
                        PtpEvent::CongestedPortTxDone {
                            ptp_origin_gm_ns: f.ptp_origin_gm_ns,
                        },
                    );
                }

                // Relay downstream to all uncongested clients (zero queueing delay).
                let link_prop = self.cfg.link_prop_delay_ns;
                for client_idx in 1..self.client_clocks.len() {
                    queue.schedule_after(
                        now,
                        link_prop,
                        PtpEvent::ClientRxSync {
                            client_idx,
                            reconstructed_gm_ns: gm_at_bridge_ns + link_prop as f64,
                        },
                    );
                }

                // Steer the bridge's own clock after forwarding (matches syncsim gptp.cc).
                self.bridge_clock.on_sync(now, gm_at_bridge_ns);
            }
            PtpEvent::CongestedPortTxDone { ptp_origin_gm_ns } => {
                // If the frame that just finished serializing was a gPTP Sync, deliver it to
                // client[0] at its SFD-equivalent arrival time (`now - ser_ns + prop`), removing
                // the Sync's own serialization floor while preserving true egress queueing delay
                // (matches syncsim S1 timestamping model).
                if let Some(origin_at_enqueue_ns) = ptp_origin_gm_ns {
                    let prop = self.cfg.link_prop_delay_ns;
                    let ser_ns = self.congested_egress.ser_ns(PTP_SYNC_BYTES);
                    let sfd_arrival =
                        SimTimeNs(now.as_ns().saturating_sub(ser_ns).saturating_add(prop));
                    queue.schedule(
                        sfd_arrival.max(now),
                        PtpEvent::ClientRxSync {
                            client_idx: 0,
                            reconstructed_gm_ns: origin_at_enqueue_ns
                                + prop as f64
                                + (sfd_arrival.as_ns().saturating_sub(now.as_ns()) as f64)
                                - (prop as f64 - ser_ns as f64).min(0.0),
                        },
                    );
                }

                // Pop next frame from strict-priority egress queues (`q0` before `q1`).
                if let Some((done_ns, f)) = self.congested_egress.on_tx_complete(now) {
                    queue.schedule(
                        done_ns,
                        PtpEvent::CongestedPortTxDone {
                            ptp_origin_gm_ns: f.ptp_origin_gm_ns,
                        },
                    );
                }
            }
            PtpEvent::ClientRxSync {
                client_idx,
                reconstructed_gm_ns,
            } => {
                self.client_clocks[client_idx].on_sync(now, reconstructed_gm_ns);
            }
            PtpEvent::BgTrafficSend { src_idx } => {
                // src_idx 0 = cHi (class 0), src_idx 1/2 = cBe1/cBe2 (class 1).
                let class = if src_idx == 0 { 0 } else { 1 };
                let frame = QueuedFrame {
                    enqueued_at: now,
                    bytes: DATA_FRAME_BYTES,
                    class,
                    ptp_origin_gm_ns: None,
                };
                if let Some((done_ns, f)) = self.congested_egress.submit(now, frame) {
                    queue.schedule(
                        done_ns,
                        PtpEvent::CongestedPortTxDone {
                            ptp_origin_gm_ns: f.ptp_origin_gm_ns,
                        },
                    );
                }
                // Physical 100 Mbps ingress NIC pacing: consecutive frames from the same source
                // cannot arrive faster than one serialization time; shifted exponential preserves
                // the exact configured mean inter-arrival gap (160 us -> ~47.3 Mbps/source).
                let min_gap = self.congested_egress.ser_ns(DATA_FRAME_BYTES);
                let exp_mean = (self.cfg.contention_mean_gap_ns - min_gap as f64).max(1.0);
                let gap = min_gap + self.rng.next_exp_ns(exp_mean);
                let next = now.saturating_add_ns(gap);
                if next < self.duration_ns() {
                    queue.schedule(next, PtpEvent::BgTrafficSend { src_idx });
                }
            }
        }
    }

    fn signals(&self) -> Vec<(&'static str, f64)> {
        vec![
            (
                "swCore.bridge_offset_us",
                self.bridge_clock.last_offset_s * 1e6,
            ),
            (
                "sink.sink_offset_us",
                self.client_clocks[0].last_offset_s * 1e6,
            ),
            (
                "sink.sink_peak_offset_us",
                self.client_clocks[0].peak_abs_offset_s * 1e6,
            ),
            ("sink.ptp_drops", self.congested_egress.ptp_dropped as f64),
            ("swCore.q0_drops", self.congested_egress.dropped[0] as f64),
            ("swCore.q1_drops", self.congested_egress.dropped[1] as f64),
        ]
    }

    fn monitors(&self) -> Vec<Monitor<Self>> {
        if !self.cfg.enable_qos_contention {
            vec![Monitor::requirement(Self::ptp_001)
                .at_end()
                .satisfied_by("PtpSwitchLan.sink")
                .messages(
                    "All nodes converged within <= 2 us steady-state gPTP offset",
                    "Steady-state gPTP offset exceeded 2 us limit",
                )
                .with_margin(|s: &Self| {
                    let r = s.ptp_001();
                    r.max_final_offset_s.value() - r.actual_final_offset_s.value()
                })
                .with_evidence(|s: &Self| {
                    json!({
                        "bridge_peak_us": s.bridge_clock.peak_abs_offset_s * 1e6,
                        "bridge_final_us": s.bridge_clock.last_offset_s * 1e6,
                        "client0_peak_us": s.client_clocks[0].peak_abs_offset_s * 1e6,
                        "client0_final_us": s.client_clocks[0].last_offset_s * 1e6,
                        "client1_peak_us": s.client_clocks.get(1).map(|c| c.peak_abs_offset_s * 1e6),
                        "client1_final_us": s.client_clocks.get(1).map(|c| c.last_offset_s * 1e6),
                        "sync_samples": s.client_clocks[0].sync_samples,
                    })
                })]
        } else {
            vec![
                Monitor::requirement(Self::ptp_002)
                    .at_end()
                    .satisfied_by("PtpSwitchLan.swCore")
                    .messages(
                        "Congested sink peak gPTP offset stayed <= 150 us under strict-priority QoS",
                        "Congested sink peak gPTP offset exceeded 150 us limit",
                    )
                    .with_margin(|s: &Self| {
                        let r = s.ptp_002();
                        r.max_peak_offset_s.value() - r.actual_peak_offset_s.value()
                    })
                    .with_evidence(|s: &Self| {
                        json!({
                            "untagged_class": s.congested_egress.untagged_class,
                            "sink_peak_offset_us": s.sink_peak_offset_s() * 1e6,
                            "sink_final_offset_us": s.client_clocks[0].last_offset_s * 1e6,
                            "q0_max_sojourn_us": s.congested_egress.max_sojourn_ns[0] as f64 * 1e-3,
                            "q1_max_sojourn_us": s.congested_egress.max_sojourn_ns[1] as f64 * 1e-3,
                            "q0_dropped": s.congested_egress.dropped[0],
                            "q1_dropped": s.congested_egress.dropped[1],
                        })
                    }),
                Monitor::requirement(Self::ptp_003)
                    .at_end()
                    .satisfied_by("PtpSwitchLan.swCore")
                    .messages(
                        "Zero gPTP frames dropped on congested switch egress",
                        "gPTP frames dropped on congested switch egress",
                    )
                    .with_margin(|s: &Self| {
                        let r = s.ptp_003();
                        r.max_ptp_drops - r.actual_ptp_drops
                    })
                    .with_evidence(|s: &Self| {
                        json!({
                            "untagged_class": s.congested_egress.untagged_class,
                            "ptp_enqueued": s.congested_egress.ptp_enqueued,
                            "ptp_dropped": s.congested_egress.ptp_dropped,
                            "q0_enqueued": s.congested_egress.enqueued[0],
                            "q1_enqueued": s.congested_egress.enqueued[1],
                        })
                    }),
            ]
        }
    }
}

/// Run one DES PTP scenario and return the report plus the full run.
pub fn run_ptp_scenario(name: &str, cfg: PtpDesConfig) -> ScenarioOutcome {
    let mut scenario = PtpNetworkScenario::new(name, cfg);
    let run = run_des(&mut scenario);
    ScenarioOutcome {
        report: run.to_report(MODEL_NAME),
        run,
    }
}

/// Registered DES scenarios exposed to `rsysdsl verify`.
pub fn scenarios() -> Vec<RegisteredScenario> {
    vec![
        RegisteredScenario {
            name: GPTP_SPIKE_SCENARIO,
            aliases: &["ptp-spike"],
            key: "ptp_gptp_spike",
            model: MODEL_NAME,
            description: "20 s uncongested 4-node gPTP convergence (gm->sw->client1/client2); PTP-001 must pass",
            expect_pass: true,
            requirement_ids: &["PTP-001"],
            run: || run_ptp_scenario(GPTP_SPIKE_SCENARIO, PtpDesConfig::gptp_spike()),
        },
        RegisteredScenario {
            name: QOS_PROTECTED_SCENARIO,
            aliases: &["ptp-qos-ok"],
            key: "ptp_qos_protected",
            model: MODEL_NAME,
            description: "20 s oversubscribed egress (~142 into 100 Mbps) with untagged_class=0; PTP-002 & PTP-003 must pass",
            expect_pass: true,
            requirement_ids: &["PTP-002", "PTP-003"],
            run: || run_ptp_scenario(QOS_PROTECTED_SCENARIO, PtpDesConfig::qos_protected()),
        },
        RegisteredScenario {
            name: QOS_UNPROTECTED_SCENARIO,
            aliases: &["ptp-qos-fail"],
            key: "ptp_qos_unprotected",
            model: MODEL_NAME,
            description: "Deliberately unprotected untagged_class=1 under contention; PTP-002/PTP-003 must FAIL",
            expect_pass: false,
            requirement_ids: &["PTP-002", "PTP-003"],
            run: || run_ptp_scenario(QOS_UNPROTECTED_SCENARIO, PtpDesConfig::qos_unprotected()),
        },
    ]
}

/// Merged verification report for `rsysdsl audit/trace-matrix --model ptp-switch --verify`.
/// Combines the passing DES scenarios (`PTP-001`..`PTP-003`) and the exhaustive BFS BMCA
/// proof (`PTP-004`).
pub fn verification_report() -> VerificationReport {
    let mut verdicts: Vec<VerificationVerdict> = Vec::new();
    for s in scenarios().into_iter().filter(|s| s.expect_pass) {
        verdicts.extend((s.run)().report.verdicts);
    }
    let bmca = crate::bfs_bmca::check_bmca_safety(true, true);
    verdicts.push(VerificationVerdict {
        req_id: "PTP-004".to_string(),
        req_name: "BmcaFailoverSafetyRequirement".to_string(),
        status: if bmca.status == sysml_ir::Verdict::Pass {
            Verdict::Pass
        } else {
            Verdict::Fail
        },
        scenario: "ptp-bmca-nominal".to_string(),
        satisfied_by: "PtpSwitchLan.swCore".to_string(),
        evidence: json!({
            "distinct_states": bmca.distinct_states,
            "generated_states": bmca.generated_states,
            "depth": bmca.depth,
            "elapsed_ms": bmca.elapsed_ms,
        }),
        message: "Exhaustive BFS proved no dual-master split-brain and safe holdover on GM loss"
            .to_string(),
    });
    VerificationReport::from_verdicts(MODEL_NAME, verdicts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gptp_spike_converges_and_matches_syncsim_drift_proportionality() {
        let mut sc = PtpNetworkScenario::new(GPTP_SPIKE_SCENARIO, PtpDesConfig::gptp_spike());
        let run = run_des(&mut sc);
        assert!(
            run.status.is_pass(),
            "PTP-001 should pass: {:#?}",
            run.verdicts
        );

        // Cross-check against syncsim/baselines/gptp-spike.json:
        // - all nodes converge to ~0 us
        // - peak offset strictly scales with |drift|: |client2| (350ppm) > |client1| (200ppm) > |sw| (80ppm)
        let sw_peak_us = sc.bridge_clock.peak_abs_offset_s * 1e6;
        let c1_peak_us = sc.client_clocks[0].peak_abs_offset_s * 1e6;
        let c2_peak_us = sc.client_clocks[1].peak_abs_offset_s * 1e6;
        assert!(
            c2_peak_us > c1_peak_us && c1_peak_us > sw_peak_us,
            "expected peak ordering c2 > c1 > sw, got sw={sw_peak_us:.2}us c1={c1_peak_us:.2}us c2={c2_peak_us:.2}us"
        );
        assert!(sc.max_final_abs_offset_s() < 1e-7);
        println!(
            "GPTP_SPIKE: sw={sw_peak_us:.2}us c1={c1_peak_us:.2}us c2={c2_peak_us:.2}us (syncsim baseline: 13.00 / 32.50 / 56.88 us)"
        );
    }

    #[test]
    fn qos_protected_vs_unprotected_matches_syncsim_isolation_behavior() {
        let ok = run_ptp_scenario(QOS_PROTECTED_SCENARIO, PtpDesConfig::qos_protected());
        assert!(
            ok.run.status.is_pass(),
            "untagged_class=0 must pass PTP-002 & PTP-003: {:#?}",
            ok.run.verdicts
        );

        let fail = run_ptp_scenario(QOS_UNPROTECTED_SCENARIO, PtpDesConfig::qos_unprotected());
        assert!(
            !fail.run.status.is_pass(),
            "untagged_class=1 under ~142 into 100 Mbps contention must fail PTP-002 or PTP-003: {:#?}",
            fail.run.verdicts
        );

        let ok_ev = &ok.run.verdict("PTP-002").unwrap().evidence;
        let fail_ev = &fail.run.verdict("PTP-002").unwrap().evidence;
        let ok_peak = ok_ev["sink_peak_offset_us"].as_f64().unwrap();
        let fail_peak = fail_ev["sink_peak_offset_us"].as_f64().unwrap();
        assert!(
            fail_peak > ok_peak * 2.0,
            "unprotected gPTP peak ({fail_peak:.1}us) should be >> protected ({ok_peak:.1}us)"
        );
        println!(
            "QOS_TEST: protected peak={ok_peak:.2}us (0 ptp drops), unprotected peak={fail_peak:.2}us (drops={})",
            fail.run.verdict("PTP-003").unwrap().evidence["ptp_dropped"]
        );
    }

    #[test]
    fn merged_verification_report_covers_all_four_requirements() {
        let rep = verification_report();
        assert!(rep.all_passed, "merged report must pass: {rep:#?}");
        let ids: Vec<&str> = rep.verdicts.iter().map(|v| v.req_id.as_str()).collect();
        assert_eq!(ids, vec!["PTP-001", "PTP-002", "PTP-003", "PTP-004"]);
    }
}
