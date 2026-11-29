//! Software / hardware execution concepts (D5): software partitions and their tasks, compute
//! nodes, bus channels and an AI-component marker, as macro-authored abstract bases.
//!
//! Modeling rules (read by `rsysdsl lint` rules `E003` / `E004` / `W001`, which find these
//! concepts in any IR — macro-authored or lifted — by specialization of the types below):
//! - A **partition** specializes [`sysml_std_software::SwPartition`] (or one of its markers
//!   [`sysml_std_software::AiComponent`] / [`sysml_std_software::SafetyGuardrail`]) and owns
//!   its **tasks** as part usages typed by [`sysml_std_software::SwTask`] specializations.
//! - **Timing** is in seconds: `period`, `deadline`, `wcet` (`s`); a compute node's
//!   `maxUtilization` and `cores` are dimensionless.
//! - **Allocation** uses the existing `#[sysml::allocate(from = partition_or_task, to = node)]`
//!   on the assembly that owns both usages.
//! - **ASIL** is not an attribute here: a partition's integrity level is the highest ASIL of the
//!   `#[sysml::safety_goal]` requirements it (or an ancestor) satisfies, overridden by the ASIL
//!   an `#[sysml::asil_decompose]` witness assigns to it. A **fallback** is a state named after
//!   such a goal's `safe_state` in a state machine the partition exhibits.
//!
//! Abstract bases carry units only, never numeric defaults (Golden Rule 3).

use sysml_dsl::prelude::*;

/// sysml-std library package for SW/HW execution architecture. Every base is abstract and
/// declares units with no placeholder defaults.
#[sysml::package(library, name = "SysmlStdSoftware")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
#[sysml::import("SysmlStdFlows::*")]
#[sysml::import("SysmlStdComms::*")]
pub mod sysml_std_software {
    use super::*;
    use crate::comms::sysml_std_comms::InfoChannel;
    use crate::flows::sysml_std_flows::{InfoPort, InformationFlow};

    /// Abstract software data payload exchanged between partitions (a message, a signal set).
    #[sysml::item(abstract)]
    #[sysml::specializes(InformationFlow)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct SwData {}

    /// Abstract directed software data output port. Specialize it per payload (with an
    /// `#[sysml::out_item]` of a `SwData` specialization); the receiving side is
    /// `Conjugated<...>`.
    #[sysml::port(abstract)]
    #[sysml::specializes(InfoPort)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct SwDataPort {
        #[sysml::out_item]
        pub data: SwData,
    }

    /// Abstract software data link between two partitions. Specialize it per payload port so
    /// `#[sysml::connect(interface = ...)]` checks both ends at compile time.
    #[sysml::interface(abstract)]
    #[sysml::specializes(InfoChannel)]
    #[derive(Debug, Clone, Copy)]
    pub struct SwDataLink {
        #[sysml::end]
        pub tx: SwDataPort,
        #[sysml::end]
        pub rx: Conjugated<SwDataPort>,
    }

    /// Abstract periodic task / thread executing inside a [`SwPartition`]. Timing is checked
    /// by lint `E003` (`wcet <= deadline <= period`, node utilization), not by `budget`.
    #[sysml::part(abstract)]
    #[derive(Debug, Clone, Copy)]
    pub struct SwTask {
        /// Activation period.
        #[sysml::attr(budget = "none", unit = "s")]
        pub period: Quantity<f64>,
        /// Relative deadline.
        #[sysml::attr(budget = "none", unit = "s")]
        pub deadline: Quantity<f64>,
        /// Worst-case execution time.
        #[sysml::attr(budget = "none", unit = "s")]
        pub wcet: Quantity<f64>,
    }

    /// Abstract software partition / process: owns tasks (part usages typed by `SwTask`
    /// specializations) and `SwDataPort` ports; its ASIL comes from the safety goals it
    /// satisfies.
    #[sysml::part(abstract)]
    #[derive(Debug, Clone, Copy)]
    pub struct SwPartition {}

    /// Marker: a partition whose behavior is produced by a machine-learned / AI component
    /// (ISO/PAS 8800). Lint `E004` flags it feeding an ASIL C/D partition without a guardrail.
    #[sysml::part(abstract)]
    #[sysml::specializes(SwPartition)]
    #[derive(Debug, Clone, Copy)]
    pub struct AiComponent {}

    /// Marker: an explicit safety monitor / guardrail partition (plausibility checker, RSS
    /// monitor) that may mediate QM or AI data into ASIL C/D consumers.
    #[sysml::part(abstract)]
    #[sysml::specializes(SwPartition)]
    #[derive(Debug, Clone, Copy)]
    pub struct SafetyGuardrail {}

    /// Abstract compute node (ECU / SoC / MCU core cluster) that partitions and tasks are
    /// allocated to. Utilization limit = `maxUtilization * cores` (lint `E003`).
    #[sysml::part(abstract)]
    #[derive(Debug, Clone, Copy)]
    pub struct ComputeNode {
        /// Number of cores tasks may be scheduled on.
        #[sysml::attr(dimensionless)]
        pub cores: i64,
        /// Schedulable utilization limit per core (0..1).
        #[sysml::attr(dimensionless)]
        pub max_utilization: f64,
    }

    /// Abstract bus / channel (CAN-FD, Automotive Ethernet, UART) carrying software data.
    #[sysml::part(abstract)]
    #[derive(Debug, Clone, Copy)]
    pub struct BusChannel {
        /// Worst-case transfer latency (a `latency` budget contributor).
        #[sysml::attr(budget = "latency", unit = "s")]
        pub latency: Quantity<f64>,
    }
}
