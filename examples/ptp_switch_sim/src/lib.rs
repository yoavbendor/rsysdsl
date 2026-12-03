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
