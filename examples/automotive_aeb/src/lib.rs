//! Two-stage automotive AEB (Autonomous Emergency Braking) SW/HW execution model, authored with
//! macros on `sysml-std`'s `SysmlStdSoftware` package.
//!
//! - **Stage 1 (shallow)** — packages `AebTypes`, `AebRequirements`, `AebShallow`: perception AI,
//!   brake safety monitor (guardrail) and brake actuator wired by typed data links, with the
//!   safety goal `REQ-SAFE-01` (ASIL D). No timing, no hardware: `rsysdsl lint` reports only
//!   `W001` for the two unallocated ASIL D partitions.
//! - **Stage 2 (enriched)** — adds package `AebEnriched`: the Stage 1 partitions specialized
//!   with tasks (`period` / `deadline` / `wcet` in `s`), the `AdasSoc` / `SafetyMcu` compute
//!   nodes, the `CanFdBus` channel and the allocations. Lints clean (no `E003`/`E004`/`W001`).
//!
//! ASIL is not an attribute: a partition's ASIL is the one of the `#[sysml::safety_goal]` it
//! satisfies (`REQ-SAFE-01`); `PerceptionAi` satisfies none, i.e. QM.
//!
//! Open in this model (not in the source example either): the goal's FTTI (TBD), the binding of
//! each data link to `CanFdBus` and the bus fault modes (Drop, Delay, Corrupt; recorded as docs).
//!
//! ## `E001` / `E002` are compile errors on the macro path
//!
//! The builder example checked broken connections (`E001`) and dangling `satisfy` (`E002`) at
//! run time; here `rustc` rejects them. Control (compiles):
//!
//! ```
//! use sysml_dsl::prelude::*;
//! use automotive_aeb::aeb_shallow::{BrakeActuator, BrakeSafetyMonitor};
//! use automotive_aeb::aeb_types::BrakeCommandLink;
//! #[sysml::part]
//! #[sysml::connect(interface = BrakeCommandLink, name = "ok", from = mon.brake_cmd_out, to = act.brake_cmd_in)]
//! #[derive(Debug, Clone, Copy)]
//! pub struct Wired { #[sysml::part] pub mon: BrakeSafetyMonitor, #[sysml::part] pub act: BrakeActuator }
//! fn main() {}
//! ```
//!
//! `E001` payload type mismatch (obstacle list into a brake command input):
//!
//! ```compile_fail
//! use sysml_dsl::prelude::*;
//! use automotive_aeb::aeb_shallow::{BrakeActuator, PerceptionAi};
//! use automotive_aeb::aeb_types::BrakeCommandLink;
//! #[sysml::part]
//! #[sysml::connect(interface = BrakeCommandLink, name = "mismatch", from = ai.obstacles_out, to = act.brake_cmd_in)]
//! #[derive(Debug, Clone, Copy)]
//! pub struct Wired { #[sysml::part] pub ai: PerceptionAi, #[sysml::part] pub act: BrakeActuator }
//! fn main() {}
//! ```
//!
//! `E001` missing port:
//!
//! ```compile_fail
//! use sysml_dsl::prelude::*;
//! use automotive_aeb::aeb_shallow::{BrakeActuator, BrakeSafetyMonitor};
//! use automotive_aeb::aeb_types::BrakeCommandLink;
//! #[sysml::part]
//! #[sysml::connect(interface = BrakeCommandLink, name = "dangling", from = mon.non_existent_port, to = act.brake_cmd_in)]
//! #[derive(Debug, Clone, Copy)]
//! pub struct Wired { #[sysml::part] pub mon: BrakeSafetyMonitor, #[sysml::part] pub act: BrakeActuator }
//! fn main() {}
//! ```
//!
//! `E002` dangling `satisfy` (no such requirement):
//!
//! ```compile_fail
//! use sysml_dsl::prelude::*;
//! #[sysml::part]
//! #[sysml::satisfy(req = ReqNonexistent99, id = "REQ-NONEXISTENT-99")]
//! #[derive(Debug, Clone, Copy)]
//! pub struct Monitor {}
//! fn main() {}
//! ```

use sysml_dsl::prelude::*;

/// Payloads, ports and links shared by both stages.
#[sysml::package(name = "AebTypes")]
#[sysml::import("SysmlStdSoftware::*")]
pub mod aeb_types {
    use super::*;
    use sysml_std::prelude::{SwData, SwDataLink, SwDataPort};

    /// Detected obstacles produced by perception.
    #[sysml::item]
    #[sysml::specializes(SwData)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct ObstacleList {}

    /// Emergency brake command.
    #[sysml::item]
    #[sysml::specializes(SwData)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct BrakeCommand {}

    #[sysml::port]
    #[sysml::specializes(SwDataPort)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct ObstacleListPort {
        #[sysml::out_item]
        pub obstacles: ObstacleList,
    }

    #[sysml::port]
    #[sysml::specializes(SwDataPort)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct BrakeCommandPort {
        #[sysml::out_item]
        pub brake_cmd: BrakeCommand,
    }

    #[sysml::interface]
    #[sysml::specializes(SwDataLink)]
    #[derive(Debug, Clone, Copy)]
    pub struct ObstacleListLink {
        #[sysml::end]
        pub tx: ObstacleListPort,
        #[sysml::end]
        pub rx: Conjugated<ObstacleListPort>,
    }

    #[sysml::interface]
    #[sysml::specializes(SwDataLink)]
    #[derive(Debug, Clone, Copy)]
    pub struct BrakeCommandLink {
        #[sysml::end]
        pub tx: BrakeCommandPort,
        #[sysml::end]
        pub rx: Conjugated<BrakeCommandPort>,
    }
}

/// Safety goal of the AEB function.
#[sysml::package(name = "AebRequirements")]
#[sysml::import("ISO26262Metadata::*")]
pub mod aeb_requirements {
    use super::*;

    /// AEB shall command emergency braking safely even if PerceptionAI outputs are erroneous.
    #[sysml::requirement(id = "REQ-SAFE-01")]
    #[sysml::safety_goal(asil = AsilD, safe_state = "SafeStop")]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct AebSafeBrakingGoal {}
}

/// Stage 1: shallow logical SW architecture (no timing, no hardware).
#[sysml::package(name = "AebShallow")]
#[sysml::import("SysmlStdSoftware::*")]
#[sysml::import("AebTypes::*")]
#[sysml::import("AebRequirements::*")]
pub mod aeb_shallow {
    use super::aeb_requirements::AebSafeBrakingGoal;
    use super::aeb_types::*;
    use super::*;
    use sysml_std::prelude::{AiComponent, SafetyGuardrail, SwPartition};

    /// Camera/radar object detection (machine-learned). Source: System Concept §2.1.
    #[sysml::part]
    #[sysml::specializes(AiComponent)]
    #[derive(Debug, Clone, Copy)]
    pub struct PerceptionAi {
        #[sysml::port]
        pub obstacles_out: ObstacleListPort,
    }

    /// Plausibility monitor between perception and actuation (ASIL D guardrail).
    /// Source: Safety Concept §3.1.
    #[sysml::part]
    #[sysml::specializes(SafetyGuardrail)]
    #[sysml::satisfy(req = AebSafeBrakingGoal, id = "REQ-SAFE-01")]
    #[derive(Debug, Clone, Copy)]
    pub struct BrakeSafetyMonitor {
        #[sysml::port]
        pub obstacles_in: Conjugated<ObstacleListPort>,
        #[sysml::port]
        pub brake_cmd_out: BrakeCommandPort,
    }

    /// Hydraulic brake actuation software (ASIL D through the safety goal it realizes).
    #[sysml::part]
    #[sysml::specializes(SwPartition)]
    #[sysml::satisfy(req = AebSafeBrakingGoal, id = "REQ-SAFE-01")]
    #[derive(Debug, Clone, Copy)]
    pub struct BrakeActuator {
        #[sysml::port]
        pub brake_cmd_in: Conjugated<BrakeCommandPort>,
    }

    /// Stage 1 AEB software system.
    #[sysml::part]
    #[sysml::connect(interface = ObstacleListLink, name = "perceptionToMonitor", from = perception_ai.obstacles_out, to = brake_safety_monitor.obstacles_in)]
    #[sysml::connect(interface = BrakeCommandLink, name = "monitorToActuator", from = brake_safety_monitor.brake_cmd_out, to = brake_actuator.brake_cmd_in)]
    #[derive(Debug, Clone, Copy)]
    pub struct AebSystem {
        #[sysml::part]
        pub perception_ai: PerceptionAi,
        #[sysml::part]
        pub brake_safety_monitor: BrakeSafetyMonitor,
        #[sysml::part]
        pub brake_actuator: BrakeActuator,
    }
}

/// Stage 2: tasks with timing, compute nodes, bus and allocations.
#[sysml::package(name = "AebEnriched")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
#[sysml::import("SysmlStdSoftware::*")]
#[sysml::import("AebTypes::*")]
#[sysml::import("AebShallow::*")]
pub mod aeb_enriched {
    use super::aeb_shallow::{BrakeActuator, BrakeSafetyMonitor, PerceptionAi};
    use super::aeb_types::*;
    use super::*;
    use sysml_std::prelude::{BusChannel, ComputeNode, SwTask};

    /// Object detection task. Source: src/perception/detector.cpp:88.
    #[sysml::part]
    #[sysml::specializes(SwTask)]
    #[derive(Debug, Clone, Copy)]
    pub struct ObjectDetectTask {
        #[sysml::attr(redefines = "period", default = 0.050, unit = "s")]
        pub period: Quantity<f64>,
        #[sysml::attr(redefines = "deadline", default = 0.040, unit = "s")]
        pub deadline: Quantity<f64>,
        #[sysml::attr(redefines = "wcet", default = 0.022, unit = "s")]
        pub wcet: Quantity<f64>,
    }

    /// Plausibility check task. Source: src/safety/aeb_monitor.cpp:142.
    #[sysml::part]
    #[sysml::specializes(SwTask)]
    #[derive(Debug, Clone, Copy)]
    pub struct PlausibilityCheckTask {
        #[sysml::attr(redefines = "period", default = 0.010, unit = "s")]
        pub period: Quantity<f64>,
        #[sysml::attr(redefines = "deadline", default = 0.005, unit = "s")]
        pub deadline: Quantity<f64>,
        #[sysml::attr(redefines = "wcet", default = 0.0018, unit = "s")]
        pub wcet: Quantity<f64>,
    }

    /// Hydraulic valve driver task. Source: src/actuation/brake_drv.cpp:64.
    #[sysml::part]
    #[sysml::specializes(SwTask)]
    #[derive(Debug, Clone, Copy)]
    pub struct HydraulicValveTask {
        #[sysml::attr(redefines = "period", default = 0.010, unit = "s")]
        pub period: Quantity<f64>,
        #[sysml::attr(redefines = "deadline", default = 0.004, unit = "s")]
        pub deadline: Quantity<f64>,
        #[sysml::attr(redefines = "wcet", default = 0.0012, unit = "s")]
        pub wcet: Quantity<f64>,
    }

    /// `PerceptionAi` with its task.
    #[sysml::part]
    #[sysml::specializes(PerceptionAi)]
    #[derive(Debug, Clone, Copy)]
    pub struct PerceptionAiSw {
        #[sysml::part]
        pub object_detect: ObjectDetectTask,
        #[sysml::port(redefines)]
        pub obstacles_out: ObstacleListPort,
    }

    /// `BrakeSafetyMonitor` with its task.
    #[sysml::part]
    #[sysml::specializes(BrakeSafetyMonitor)]
    #[derive(Debug, Clone, Copy)]
    pub struct BrakeSafetyMonitorSw {
        #[sysml::part]
        pub plausibility_check: PlausibilityCheckTask,
        #[sysml::port(redefines)]
        pub obstacles_in: Conjugated<ObstacleListPort>,
        #[sysml::port(redefines)]
        pub brake_cmd_out: BrakeCommandPort,
    }

    /// `BrakeActuator` with its task.
    #[sysml::part]
    #[sysml::specializes(BrakeActuator)]
    #[derive(Debug, Clone, Copy)]
    pub struct BrakeActuatorSw {
        #[sysml::part]
        pub hydraulic_valve: HydraulicValveTask,
        #[sysml::port(redefines)]
        pub brake_cmd_in: Conjugated<BrakeCommandPort>,
    }

    /// ADAS SoC (EDF scheduling).
    #[sysml::part]
    #[sysml::specializes(ComputeNode)]
    #[derive(Debug, Clone, Copy)]
    pub struct AdasSoc {
        #[sysml::attr(redefines = "cores", default = 4, dimensionless)]
        pub cores: i64,
        #[sysml::attr(redefines = "maxUtilization", default = 0.80, dimensionless)]
        pub max_utilization: f64,
    }

    /// Safety MCU (fixed-priority scheduling).
    #[sysml::part]
    #[sysml::specializes(ComputeNode)]
    #[derive(Debug, Clone, Copy)]
    pub struct SafetyMcu {
        #[sysml::attr(redefines = "cores", default = 2, dimensionless)]
        pub cores: i64,
        #[sysml::attr(redefines = "maxUtilization", default = 0.70, dimensionless)]
        pub max_utilization: f64,
    }

    /// CAN-FD vehicle bus; fault modes Drop, Delay, Corrupt.
    #[sysml::part]
    #[sysml::specializes(BusChannel)]
    #[derive(Debug, Clone, Copy)]
    pub struct CanFdBus {
        #[sysml::attr(redefines = "latency", default = 0.002, unit = "s")]
        pub latency: Quantity<f64>,
    }

    /// Stage 2 AEB SW/HW system.
    #[sysml::part]
    #[sysml::connect(interface = ObstacleListLink, name = "perceptionToMonitor", from = perception_ai.obstacles_out, to = brake_safety_monitor.obstacles_in)]
    #[sysml::connect(interface = BrakeCommandLink, name = "monitorToActuator", from = brake_safety_monitor.brake_cmd_out, to = brake_actuator.brake_cmd_in)]
    #[sysml::allocate(name = "allocPerception", from = perception_ai, to = adas_soc)]
    #[sysml::allocate(name = "allocMonitor", from = brake_safety_monitor, to = safety_mcu)]
    #[sysml::allocate(name = "allocActuator", from = brake_actuator, to = safety_mcu)]
    #[derive(Debug, Clone, Copy)]
    pub struct AebEnrichedSystem {
        #[sysml::part]
        pub perception_ai: PerceptionAiSw,
        #[sysml::part]
        pub brake_safety_monitor: BrakeSafetyMonitorSw,
        #[sysml::part]
        pub brake_actuator: BrakeActuatorSw,
        #[sysml::part]
        pub adas_soc: AdasSoc,
        #[sysml::part]
        pub safety_mcu: SafetyMcu,
        #[sysml::part]
        pub can_fd_bus: CanFdBus,
    }
}

fn base_packages() -> Vec<sysml_dsl::ir::Package> {
    let mut pkgs = sysml_std::std_packages();
    pkgs.push(sysml_emit::iso26262_metadata_package());
    pkgs.push(aeb_types::sysml_package());
    pkgs.push(aeb_requirements::sysml_package());
    pkgs.push(aeb_shallow::sysml_package());
    pkgs
}

/// Stage 1 (shallow) model: sysml-std + ISO 26262 metadata + types, requirements, shallow SW.
pub fn build_stage1_model() -> Model {
    Model::new(base_packages())
}

/// Stage 2 (enriched) model: Stage 1 plus tasks, compute nodes, bus and allocations.
pub fn build_stage2_model() -> Model {
    let mut pkgs = base_packages();
    pkgs.push(aeb_enriched::sysml_package());
    Model::new(pkgs)
}

sysml_emit::sysml_checks!(
    mod stage1 = build_stage1_model,
    allow("W001", "BrakeActuator", "this first stage has no allocation yet"),
    allow("W001", "BrakeSafetyMonitor", "this first stage has no allocation yet"),
);
sysml_emit::sysml_checks!(mod stage2 = build_stage2_model);
