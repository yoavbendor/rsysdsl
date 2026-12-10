//! Dual-engine verification runner for `ptp-switch` (three-tier rule:
//! `ptp-switch` <- `ptp-switch-sim` -> `sysml-sim`).
//!
//! - [`bfs_bmca`]: exhaustive explicit-state BFS/DFID verification of IEEE 802.1AS BMCA
//!   failover and holdover safety invariants (`PTP-004`).
//! - `des_ptp` (WP4): pure-Rust nanosecond DES gPTP + strict-priority egress QoS scenarios
//!   verifying `PTP-001`..`PTP-003` and cross-checked against `syncsim/baselines/*.json`.

pub mod bfs_bmca;
pub mod des_ptp;
pub use bfs_bmca::bfs_checks;
pub use des_ptp::{scenarios, verification_report};

/// Model name used in verification reports (the `#[sysml::package]` name).
pub const MODEL_NAME: &str = "PtpSwitchModel";

/// Block diagram for the live page: grandmaster sync through the bridge to the client.
pub fn diagram() -> sysml_sim::live::Diagram {
    sysml_sim::live::Diagram::default()
        .block("GrandMaster", "Grandmaster", 150.0, 200.0, &[])
        .block(
            "Switch",
            "Time-aware switch",
            500.0,
            200.0,
            &["bridge_offset_us", "q0_drops", "q1_drops"],
        )
        .block(
            "Client",
            "Client clock",
            850.0,
            200.0,
            &["sink_offset_us", "sink_peak_offset_us", "ptp_drops"],
        )
        .flow("GrandMaster", "Switch", "bridge_offset_us", "sync")
        .flow("Switch", "Client", "sink_offset_us", "sync")
}
