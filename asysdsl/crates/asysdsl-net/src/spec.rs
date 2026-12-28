//! Resolved network specification mirroring `sysml-net` (`SysmlStdNet`) vocabulary and defaults.
//! All quantities use SI units (seconds, bit/s, bytes, ppm).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum NodeKind {
    Sensor,
    Ecu,
    Mcu,
    Actuator,
    #[default]
    EndStation,
    Bridge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum BridgeKind {
    #[default]
    TimeAware,
    Transparent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum ForwardingMode {
    #[default]
    StoreAndForward,
    CutThrough,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum UnknownMulticast {
    #[default]
    Flood,
    Drop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum LoopProtection {
    #[default]
    None,
    Stp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum TimestampPoint {
    #[default]
    Phy,
    Mac,
    Software,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum TxPattern {
    #[default]
    Paced,
    PerLineBurst,
    SingleBurst,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum IpVersion {
    #[default]
    Ipv4,
    Ipv6,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum TraceLevel {
    Summary,
    #[default]
    Events,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ServoState {
    Unlocked = 0,
    Locking = 1,
    Locked = 2,
    Holdover = 3,
}

impl ServoState {
    pub const NAMES: [&'static str; 4] = ["unlocked", "locking", "locked", "holdover"];

    pub fn as_str(self) -> &'static str {
        Self::NAMES[self as usize]
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Allow {
    pub check: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TcamAction {
    Drop,
    Redirect { port: String },
    Requeue { queue: u8 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TcamRule {
    pub name: String,
    #[serde(default)]
    pub on_ports: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vlan: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pcp: Option<u8>,
    pub action: TcamAction,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClockSpec {
    #[serde(default = "default_nominal_drift")]
    pub nominal_drift_ppm: f64,
    #[serde(default = "default_initial_offset")]
    pub initial_offset_s: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drift_ppm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_offset_s: Option<f64>,
    #[serde(default = "default_ts_res")]
    pub timestamp_resolution_s: f64,
    #[serde(default)]
    pub timestamp_jitter_s: f64,
    #[serde(default)]
    pub timestamp_point: TimestampPoint,
    #[serde(default)]
    pub drift_wander_ppm_per_s: f64,
}

fn default_nominal_drift() -> f64 {
    50.0
}
fn default_initial_offset() -> f64 {
    10e-6
}
fn default_ts_res() -> f64 {
    8e-9
}

impl Default for ClockSpec {
    fn default() -> Self {
        Self {
            nominal_drift_ppm: default_nominal_drift(),
            initial_offset_s: default_initial_offset(),
            drift_ppm: None,
            start_offset_s: None,
            timestamp_resolution_s: default_ts_res(),
            timestamp_jitter_s: 0.0,
            timestamp_point: TimestampPoint::Phy,
            drift_wander_ppm_per_s: 0.0,
        }
    }
}

/// PI servo settings matching `sysml-net`'s `ClockServo` defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServoSettings {
    #[serde(default = "default_kp")]
    pub kp: f64,
    #[serde(default = "default_ki")]
    pub ki: f64,
    #[serde(default = "default_freq_clamp")]
    pub freq_clamp_ppm: f64,
    #[serde(default = "default_max_freq_step")]
    pub max_freq_step_ppm: f64,
    #[serde(default = "default_step_thresh")]
    pub step_threshold_s: f64,
    #[serde(default = "default_lock_thresh")]
    pub lock_threshold_s: f64,
    #[serde(default = "default_lock_count")]
    pub lock_count: u32,
}

fn default_kp() -> f64 {
    0.7
}
fn default_ki() -> f64 {
    0.4
}
fn default_freq_clamp() -> f64 {
    500.0
}
fn default_max_freq_step() -> f64 {
    50.0
}
fn default_step_thresh() -> f64 {
    1e-3
}
fn default_lock_thresh() -> f64 {
    1e-6
}
fn default_lock_count() -> u32 {
    3
}

impl Default for ServoSettings {
    fn default() -> Self {
        Self {
            kp: default_kp(),
            ki: default_ki(),
            freq_clamp_ppm: default_freq_clamp(),
            max_freq_step_ppm: default_max_freq_step(),
            step_threshold_s: default_step_thresh(),
            lock_threshold_s: default_lock_thresh(),
            lock_count: default_lock_count(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GptpDomainSpec {
    #[serde(default = "default_gptp_name")]
    pub name: String,
    #[serde(default)]
    pub domain_number: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grandmaster: Option<String>,
    #[serde(default = "default_log_sync")]
    pub log_sync_interval: i32,
    #[serde(default)]
    pub log_pdelay_req_interval: i32,
    #[serde(default = "default_timeout")]
    pub sync_receipt_timeout: u32,
    #[serde(default = "default_timeout")]
    pub allowed_lost_responses: u32,
    #[serde(default = "default_pdelay_thresh")]
    pub neighbor_prop_delay_thresh_s: f64,
    #[serde(default = "default_true")]
    pub as_capable_static: bool,
    #[serde(default)]
    pub bmca_enabled: bool,
    #[serde(default)]
    pub servo: ServoSettings,
}

fn default_gptp_name() -> String {
    "gptp".into()
}
fn default_log_sync() -> i32 {
    -3
}
fn default_timeout() -> u32 {
    3
}
fn default_pdelay_thresh() -> f64 {
    800e-9
}
fn default_true() -> bool {
    true
}

impl GptpDomainSpec {
    pub fn sync_interval_s(&self) -> f64 {
        2.0_f64.powi(self.log_sync_interval)
    }

    pub fn pdelay_interval_s(&self) -> f64 {
        2.0_f64.powi(self.log_pdelay_req_interval)
    }
}

impl Default for GptpDomainSpec {
    fn default() -> Self {
        Self {
            name: default_gptp_name(),
            domain_number: 0,
            grandmaster: None,
            log_sync_interval: default_log_sync(),
            log_pdelay_req_interval: 0,
            sync_receipt_timeout: default_timeout(),
            allowed_lost_responses: default_timeout(),
            neighbor_prop_delay_thresh_s: default_pdelay_thresh(),
            as_capable_static: true,
            bmca_enabled: false,
            servo: ServoSettings::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShaperSpec {
    pub rate_bps: f64,
    #[serde(default = "default_shaper_burst")]
    pub burst_b: f64,
}

fn default_shaper_burst() -> f64 {
    1542.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortSpec {
    pub name: String,
    #[serde(default = "default_link_speed")]
    pub link_speed_bps: f64,
    #[serde(default = "default_vlans")]
    pub vlans: Vec<u16>,
    #[serde(default = "default_vlan_one")]
    pub native_vlan: u16,
    #[serde(default = "default_pcp_map")]
    pub pcp_to_queue: [u8; 8],
    #[serde(default)]
    pub queue_capacity_b: [Option<f64>; 8],
    #[serde(default = "default_phy_lat")]
    pub phy_tx_latency_s: f64,
    #[serde(default = "default_phy_lat")]
    pub phy_rx_latency_s: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ip: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<Allow>,
}

fn default_link_speed() -> f64 {
    1_000_000_000.0
}
fn default_vlans() -> Vec<u16> {
    vec![1]
}
fn default_vlan_one() -> u16 {
    1
}
fn default_pcp_map() -> [u8; 8] {
    [0, 1, 2, 3, 4, 5, 6, 7]
}
fn default_phy_lat() -> f64 {
    25e-9
}

impl PortSpec {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            link_speed_bps: default_link_speed(),
            vlans: default_vlans(),
            native_vlan: 1,
            pcp_to_queue: default_pcp_map(),
            queue_capacity_b: [None; 8],
            phy_tx_latency_s: default_phy_lat(),
            phy_rx_latency_s: default_phy_lat(),
            mac: None,
            ip: None,
            allow: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaticGroupEntry {
    #[serde(default = "default_vlan_one")]
    pub vid: u16,
    pub group: String,
    #[serde(default)]
    pub ports: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManagementCpuSpec {
    #[serde(default = "default_mcu_queue")]
    pub max_queue: usize,
    #[serde(default = "default_ptp_rx_s")]
    pub ptp_rx_s: f64,
    #[serde(default = "default_ptp_tx_s")]
    pub ptp_tx_s: f64,
    #[serde(default = "default_ts_read_s")]
    pub timestamp_read_s: f64,
    #[serde(default)]
    pub background_load: f64,
    #[serde(default = "default_table_write_s")]
    pub table_write_s: f64,
    #[serde(default = "default_flash_write_s")]
    pub flash_write_s: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reboot_at_s: Option<f64>,
    #[serde(default = "default_reboot_dur_s")]
    pub reboot_duration_s: f64,
}

fn default_mcu_queue() -> usize {
    32
}
fn default_ptp_rx_s() -> f64 {
    50e-6
}
fn default_ptp_tx_s() -> f64 {
    20e-6
}
fn default_ts_read_s() -> f64 {
    50e-6
}
fn default_table_write_s() -> f64 {
    100e-6
}
fn default_flash_write_s() -> f64 {
    45e-3
}
fn default_reboot_dur_s() -> f64 {
    1.0
}

impl Default for ManagementCpuSpec {
    fn default() -> Self {
        Self {
            max_queue: default_mcu_queue(),
            ptp_rx_s: default_ptp_rx_s(),
            ptp_tx_s: default_ptp_tx_s(),
            timestamp_read_s: default_ts_read_s(),
            background_load: 0.0,
            table_write_s: default_table_write_s(),
            flash_write_s: default_flash_write_s(),
            reboot_at_s: None,
            reboot_duration_s: default_reboot_dur_s(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BridgeSpec {
    #[serde(default)]
    pub kind: BridgeKind,
    #[serde(default)]
    pub forwarding: ForwardingMode,
    #[serde(default = "default_fabric_lat")]
    pub fabric_latency_s: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_buffer_b: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multicast_entries: Option<u32>,
    #[serde(default)]
    pub unknown_multicast: UnknownMulticast,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub static_groups: Vec<StaticGroupEntry>,
    #[serde(default)]
    pub loop_protection: LoopProtection,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tcam_rules: Vec<TcamRule>,
    /// Optional explicit CPU load factor (0.0..inf) for management overload check/modeling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub management_bg_load: Option<f64>,
    /// Optional management CPU capacity in messages/sec (default: 2000 msg/s when modeled).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub management_capacity_mps: Option<f64>,
    /// Optional detailed management CPU controller model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub management: Option<ManagementCpuSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<Allow>,
}

fn default_fabric_lat() -> f64 {
    2e-6
}

impl Default for BridgeSpec {
    fn default() -> Self {
        Self {
            kind: BridgeKind::TimeAware,
            forwarding: ForwardingMode::StoreAndForward,
            fabric_latency_s: default_fabric_lat(),
            shared_buffer_b: None,
            multicast_entries: None,
            unknown_multicast: UnknownMulticast::Flood,
            static_groups: Vec::new(),
            loop_protection: LoopProtection::None,
            tcam_rules: Vec::new(),
            management_bg_load: None,
            management_capacity_mps: None,
            management: None,
            allow: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeSpec {
    pub name: String,
    pub kind: NodeKind,
    #[serde(default)]
    pub clock: ClockSpec,
    #[serde(default)]
    pub ports: Vec<PortSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bridge: Option<BridgeSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub egress_shaper: Option<ShaperSpec>,
    #[serde(default = "default_rx_proc")]
    pub rx_processing_s: f64,
    #[serde(default = "default_reasm_timeout")]
    pub reassembly_timeout_s: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reassembly_buffer_b: Option<f64>,
    #[serde(default)]
    pub grandmaster_capable: bool,
    /// Optional primary gPTP domain name for multi-domain networks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_domain: Option<String>,
    /// Optional secondary gPTP domains this node also tracks (enables cross-domain conversion).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_domains: Vec<String>,
    /// Late startup: time when power is applied (0.0 = always on).
    #[serde(default)]
    pub power_on_s: f64,
    /// Late startup: boot duration after power_on_s before node transmits/receives.
    #[serde(default)]
    pub boot_time_s: f64,
}

fn default_rx_proc() -> f64 {
    5e-6
}
fn default_reasm_timeout() -> f64 {
    50e-3
}

impl NodeSpec {
    pub fn end_station(name: impl Into<String>, kind: NodeKind, ports: Vec<PortSpec>) -> Self {
        Self {
            name: name.into(),
            kind,
            clock: ClockSpec::default(),
            ports,
            bridge: None,
            egress_shaper: None,
            rx_processing_s: default_rx_proc(),
            reassembly_timeout_s: default_reasm_timeout(),
            reassembly_buffer_b: None,
            grandmaster_capable: matches!(kind, NodeKind::Ecu | NodeKind::Mcu),
            time_domain: None,
            other_domains: Vec::new(),
            power_on_s: 0.0,
            boot_time_s: 0.0,
        }
    }

    pub fn bridge(name: impl Into<String>, ports: Vec<PortSpec>, spec: BridgeSpec) -> Self {
        Self {
            name: name.into(),
            kind: NodeKind::Bridge,
            clock: ClockSpec::default(),
            ports,
            bridge: Some(spec),
            egress_shaper: None,
            rx_processing_s: 0.0,
            reassembly_timeout_s: 0.0,
            reassembly_buffer_b: None,
            grandmaster_capable: false,
            time_domain: None,
            other_domains: Vec::new(),
            power_on_s: 0.0,
            boot_time_s: 0.0,
        }
    }

    pub fn ready_at_s(&self) -> f64 {
        self.power_on_s + self.boot_time_s
    }

    pub fn port(&self, name: &str) -> Option<(usize, &PortSpec)> {
        self.ports.iter().enumerate().find(|(_, p)| p.name == name)
    }

    pub fn port_mut(&mut self, name: &str) -> Option<&mut PortSpec> {
        self.ports.iter_mut().find(|p| p.name == name)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinkSpec {
    pub name: String,
    pub a_node: String,
    pub a_port: String,
    pub b_node: String,
    pub b_port: String,
    #[serde(default = "default_link_delay")]
    pub delay_ab_s: f64,
    #[serde(default = "default_link_delay")]
    pub delay_ba_s: f64,
    #[serde(default)]
    pub bit_error_rate: f64,
    #[serde(default)]
    pub connected_at_s: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disconnected_at_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconnected_at_s: Option<f64>,
    #[serde(default)]
    pub link_up_time_s: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<Allow>,
}

impl LinkSpec {
    pub fn is_up_at(&self, t_s: f64) -> bool {
        if t_s < self.connected_at_s + self.link_up_time_s {
            return false;
        }
        if let Some(disc) = self.disconnected_at_s {
            if t_s >= disc {
                match self.reconnected_at_s {
                    Some(rec) => return t_s >= rec + self.link_up_time_s,
                    None => return false,
                }
            }
        }
        true
    }
}

fn default_link_delay() -> f64 {
    25e-9
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamSpec {
    pub name: String,
    pub from_node: String,
    pub from_port: String,
    pub to_node: String,
    pub to_port: String,
    #[serde(default = "default_vlan_one")]
    pub vlan: u16,
    #[serde(default = "default_pcp")]
    pub pcp: u8,
    #[serde(default = "default_bytes")]
    pub bytes_per_frame: f64,
    #[serde(default = "default_udp_pay")]
    pub udp_payload_b: f64,
    #[serde(default = "default_period")]
    pub period_s: f64,
    #[serde(default)]
    pub phase_s: f64,
    #[serde(default)]
    pub pattern: TxPattern,
    #[serde(default = "default_one")]
    pub active_fraction: f64,
    #[serde(default = "default_lines")]
    pub lines_per_frame: u32,
    #[serde(default)]
    pub ip: IpVersion,
    #[serde(default = "default_mtu")]
    pub mtu: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default)]
    pub broadcast: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<Allow>,
}

fn default_pcp() -> u8 {
    0
}
fn default_bytes() -> f64 {
    1400.0
}
fn default_udp_pay() -> f64 {
    1400.0
}
fn default_period() -> f64 {
    0.010
}
fn default_one() -> f64 {
    1.0
}
fn default_lines() -> u32 {
    16
}
fn default_mtu() -> u32 {
    1500
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MipiChannelSpec {
    pub name: String,
    pub camera: String,
    pub ecu: String,
    pub port: String,
    #[serde(default = "default_mipi_fps")]
    pub fps: f64,
    #[serde(default = "default_mipi_bytes")]
    pub frame_bytes: u64,
    #[serde(default = "default_mipi_transfer_s")]
    pub transfer_s: f64,
    #[serde(default = "default_mipi_fifo")]
    pub fifo_depth: usize,
}

fn default_mipi_fps() -> f64 {
    30.0
}
fn default_mipi_bytes() -> u64 {
    2_073_600
}
fn default_mipi_transfer_s() -> f64 {
    0.026_666_667
}
fn default_mipi_fifo() -> usize {
    4
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PipelineSpec {
    pub name: String,
    pub ecu: String,
    #[serde(default)]
    pub trigger_inputs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emit_stream: Option<String>,
    #[serde(default = "default_pipe_proc_s")]
    pub processing_s: f64,
    #[serde(default = "default_pipe_inflight")]
    pub max_in_flight: usize,
}

fn default_pipe_proc_s() -> f64 {
    0.002
}
fn default_pipe_inflight() -> usize {
    2
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SomeIpServiceSpec {
    pub name: String,
    pub service_id: u16,
    pub provider: String,
    #[serde(default)]
    pub subscribers: Vec<String>,
    #[serde(default)]
    pub offer_at_s: f64,
    #[serde(default)]
    pub find_at_s: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RequirementSpec {
    SyncAccuracy {
        id: String,
        max_offset_s: f64,
        #[serde(default = "default_settle")]
        settle_time_s: f64,
    },
    DomainSyncAccuracy {
        id: String,
        domain: String,
        max_offset_s: f64,
        #[serde(default = "default_settle")]
        settle_time_s: f64,
    },
    CrossDomainAccuracy {
        id: String,
        node: String,
        from_domain: String,
        to_domain: String,
        max_error_s: f64,
        #[serde(default = "default_settle")]
        settle_time_s: f64,
    },
    StreamDeadline {
        id: String,
        stream: String,
        #[serde(default)]
        max_loss_ratio: f64,
    },
    PipelineDeadline {
        id: String,
        pipeline: String,
        #[serde(default)]
        max_overrun_drops: u64,
    },
}

fn default_settle() -> f64 {
    0.5
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetSpec {
    pub system: String,
    #[serde(default = "default_one")]
    pub duration_s: f64,
    #[serde(default)]
    pub warmup_s: f64,
    #[serde(default = "default_seed")]
    pub seed: u64,
    #[serde(default)]
    pub trace_level: TraceLevel,
    #[serde(default)]
    pub gptp: GptpDomainSpec,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gptp_domains: Vec<GptpDomainSpec>,
    #[serde(default)]
    pub nodes: Vec<NodeSpec>,
    #[serde(default)]
    pub links: Vec<LinkSpec>,
    #[serde(default)]
    pub streams: Vec<StreamSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mipi_channels: Vec<MipiChannelSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pipelines: Vec<PipelineSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<SomeIpServiceSpec>,
    #[serde(default)]
    pub requirements: Vec<RequirementSpec>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub metadata: BTreeMap<String, String>,
}

fn default_seed() -> u64 {
    1
}

impl NetSpec {
    pub fn new(system: impl Into<String>) -> Self {
        Self {
            system: system.into(),
            duration_s: 1.0,
            warmup_s: 0.0,
            seed: 1,
            trace_level: TraceLevel::Events,
            gptp: GptpDomainSpec::default(),
            gptp_domains: Vec::new(),
            nodes: Vec::new(),
            links: Vec::new(),
            streams: Vec::new(),
            mipi_channels: Vec::new(),
            pipelines: Vec::new(),
            services: Vec::new(),
            requirements: Vec::new(),
            metadata: BTreeMap::new(),
        }
    }

    pub fn active_domains(&self) -> Vec<&GptpDomainSpec> {
        if self.gptp_domains.is_empty() {
            vec![&self.gptp]
        } else {
            self.gptp_domains.iter().collect()
        }
    }

    pub fn node_idx(&self, name: &str) -> Option<usize> {
        self.nodes.iter().position(|n| n.name == name)
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|e| format!("invalid NetSpec JSON: {e}"))
    }

    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self).map_err(|e| format!("JSON encode failed: {e}"))
    }
}
