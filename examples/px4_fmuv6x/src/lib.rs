//! Experiment A (doc-batched brownfield model): PX4 Autopilot on Pixhawk 6X (FMUv6X) + IO
//! co-processor + companion AI computer, authored with macros on `sysml-std`'s
//! `SysmlStdSoftware` package.
//!
//! Built from `target/px4_corpus/` (fetched via `scripts/fetch-px4-corpus.sh`) in doc batches:
//! - Batch 1 (Hardware): DS-012 FMUv6X, DS-010 Autopilot Bus, DS-019, autopilot_pixhawk_standard.md
//! - Batch 2 (SW Arch):  architecture.md, px4_systems_architecture.md, control_allocation.md, flight_modes.md
//! - Batch 3 (Comms):    uorb.md, mavlink.md, uxrce_dds.md, can_index.md
//! - Batch 4 (AI/Safe):  collision_prevention.md, obstacle_avoidance.md, path_planning_interface.md, pwm_limit.md
//!
//! - **Cycle 1 (shallow)**: packages `Px4Types`, `Px4Requirements`, `Px4Shallow`. The hardware
//!   spine (`FmuMcu`, `IoMcu`, four buses) with the FMU flight stack (ASIL C) and the IO failsafe
//!   mixer (ASIL D), wired by one typed link and no allocation. Lints only `W001` x2.
//! - **Cycle 4 (full brownfield)**: adds package `Px4Brownfield`: three compute nodes, six
//!   partitions with their tasks, six typed data links, the `PX4-SAFE-01..03` requirements, the
//!   commander guardrail (`CommanderSafetyMonitor`, fallback `ReturnMode`) and six allocations.
//!   Lints clean; strict audit 0 errors / 0 warnings.
//!
//! ASIL is not an attribute: a partition's ASIL is the one of the `#[sysml::safety_goal]` it
//! satisfies. Each ASIL C/D partition satisfies an `<Partition>Integrity` safety goal (the builder
//! lowering made the same goal per partition); `PX4-SAFE-0x` requirements carry no ASIL.
//!
//! Open in this model (recorded as `@TBD` or as docs, as in the builder example):
//! - FTTI of every integrity goal, WCET and deadline of the tasks without a value in the corpus,
//!   `maxUtilization` of the nodes, and the latency of the buses without a documented value.
//! - Binding a data link to the `BusChannel` that carries it (builder `over_bus`): no macro
//!   construct yet (connections cannot be allocation sources). Bus fault modes (Drop, Delay,
//!   Corrupt) and scheduling policies (`NuttX_WorkQueue`, `BareMetal_Failsafe`, `Linux_ROS2`) are
//!   documented on the parts, not as attributes.

use sysml_dsl::prelude::*;

/// Payloads, ports and links shared by both cycles.
#[sysml::package(name = "Px4Types")]
#[sysml::import("SysmlStdSoftware::*")]
pub mod px4_types {
    use super::*;
    use sysml_std::prelude::{SwData, SwDataLink, SwDataPort};

    /// Obstacle map published by the companion AI (`obstacleMapOut` / `obstacleMapIn`).
    #[sysml::item]
    #[sysml::specializes(SwData)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct ObstacleDistance {}

    /// Trajectory setpoint published by the companion planner (`trajectoryOut` / `trajectoryIn`).
    #[sysml::item]
    #[sysml::specializes(SwData)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct TrajectorySetpoint {}

    /// IMU sample set published by the sensor driver (`imuOut` / `imuIn`).
    #[sysml::item]
    #[sysml::specializes(SwData)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct SensorCombined {}

    /// Vehicle state estimate published by the EKF2 estimator (`vehicleStateOut` / `vehicleStateIn`).
    #[sysml::item]
    #[sysml::specializes(SwData)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct VehicleLocalPosition {}

    /// Torque and thrust setpoint from the commander (`safeSetpointOut` / `safeSetpointIn`).
    #[sysml::item]
    #[sysml::specializes(SwData)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct VehicleTorqueThrustSetpoint {}

    /// Actuator motor commands (`actuatorCmdOut` / `actuatorCmdIn`).
    #[sysml::item]
    #[sysml::specializes(SwData)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct ActuatorMotors {}

    #[sysml::port]
    #[sysml::specializes(SwDataPort)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct ObstacleDistancePort {
        #[sysml::out_item]
        pub payload: ObstacleDistance,
    }

    #[sysml::port]
    #[sysml::specializes(SwDataPort)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct TrajectorySetpointPort {
        #[sysml::out_item]
        pub payload: TrajectorySetpoint,
    }

    #[sysml::port]
    #[sysml::specializes(SwDataPort)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct SensorCombinedPort {
        #[sysml::out_item]
        pub payload: SensorCombined,
    }

    #[sysml::port]
    #[sysml::specializes(SwDataPort)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct VehicleLocalPositionPort {
        #[sysml::out_item]
        pub payload: VehicleLocalPosition,
    }

    #[sysml::port]
    #[sysml::specializes(SwDataPort)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct VehicleTorqueThrustSetpointPort {
        #[sysml::out_item]
        pub payload: VehicleTorqueThrustSetpoint,
    }

    #[sysml::port]
    #[sysml::specializes(SwDataPort)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct ActuatorMotorsPort {
        #[sysml::out_item]
        pub payload: ActuatorMotors,
    }

    #[sysml::interface]
    #[sysml::specializes(SwDataLink)]
    #[derive(Debug, Clone, Copy)]
    pub struct ObstacleDistanceLink {
        #[sysml::end]
        pub tx: ObstacleDistancePort,
        #[sysml::end]
        pub rx: Conjugated<ObstacleDistancePort>,
    }

    #[sysml::interface]
    #[sysml::specializes(SwDataLink)]
    #[derive(Debug, Clone, Copy)]
    pub struct TrajectorySetpointLink {
        #[sysml::end]
        pub tx: TrajectorySetpointPort,
        #[sysml::end]
        pub rx: Conjugated<TrajectorySetpointPort>,
    }

    #[sysml::interface]
    #[sysml::specializes(SwDataLink)]
    #[derive(Debug, Clone, Copy)]
    pub struct SensorCombinedLink {
        #[sysml::end]
        pub tx: SensorCombinedPort,
        #[sysml::end]
        pub rx: Conjugated<SensorCombinedPort>,
    }

    #[sysml::interface]
    #[sysml::specializes(SwDataLink)]
    #[derive(Debug, Clone, Copy)]
    pub struct VehicleLocalPositionLink {
        #[sysml::end]
        pub tx: VehicleLocalPositionPort,
        #[sysml::end]
        pub rx: Conjugated<VehicleLocalPositionPort>,
    }

    #[sysml::interface]
    #[sysml::specializes(SwDataLink)]
    #[derive(Debug, Clone, Copy)]
    pub struct VehicleTorqueThrustSetpointLink {
        #[sysml::end]
        pub tx: VehicleTorqueThrustSetpointPort,
        #[sysml::end]
        pub rx: Conjugated<VehicleTorqueThrustSetpointPort>,
    }

    #[sysml::interface]
    #[sysml::specializes(SwDataLink)]
    #[derive(Debug, Clone, Copy)]
    pub struct ActuatorMotorsLink {
        #[sysml::end]
        pub tx: ActuatorMotorsPort,
        #[sysml::end]
        pub rx: Conjugated<ActuatorMotorsPort>,
    }
}

/// Safety-critical requirements of Batch 2 and Batch 4 (no ASIL here: see the integrity goals).
#[sysml::package(name = "Px4Requirements")]
pub mod px4_requirements {
    use super::*;

    /// Safety-critical modes (e.g. ReturnMode) shall remain on FMU and engage if an external companion/ROS 2 mode crashes (flight_modes.md).
    #[sysml::requirement(id = "PX4-SAFE-01")]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct ExternalModeFallbackReq {}

    /// Collision prevention on FMU shall bound velocity setpoints using companion obstacle data and handle up to 200 ms vision delay or range data loss (collision_prevention.md).
    #[sysml::requirement(id = "PX4-SAFE-02")]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct CollisionPreventionGuardrailReq {}

    /// PWM_limit state machine on IO MCU shall override actuator outputs to disarmed values whenever safety switch or disarm input is asserted (pwm_limit.md, DS-012).
    #[sysml::requirement(id = "PX4-SAFE-03")]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct PwmLimitDisarmOverrideReq {}
}

/// Cycle 1 (Batch 1 only): shallow hardware spine with two on-board MCUs and physical buses; no
/// software timing and no allocation yet.
#[sysml::package(name = "Px4Shallow")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
#[sysml::import("SysmlStdSoftware::*")]
#[sysml::import("ISO26262Metadata::*")]
#[sysml::import("Px4Types::*")]
pub mod px4_shallow {
    use super::px4_types::*;
    use super::*;
    use sysml_std::prelude::{BusChannel, ComputeNode, SwPartition};

    /// STM32H753 flight MCU (NuttX work queue; scheduling policy `NuttX_WorkQueue`: docs only).
    #[sysml::part]
    #[sysml::specializes(ComputeNode)]
    #[derive(Debug, Clone, Copy)]
    pub struct FmuMcu {
        #[sysml::attr(redefines = "cores", default = 1, dimensionless)]
        pub cores: i64,
        #[sysml::attr(
            redefines = "maxUtilization",
            tbd_value = "maxUtilization not given in the public corpus",
            dimensionless
        )]
        pub max_utilization: f64,
    }

    /// STM32F103 IO MCU (bare-metal failsafe; scheduling policy `BareMetal_Failsafe`: docs only).
    #[sysml::part]
    #[sysml::specializes(ComputeNode)]
    #[derive(Debug, Clone, Copy)]
    pub struct IoMcu {
        #[sysml::attr(redefines = "cores", default = 1, dimensionless)]
        pub cores: i64,
        #[sysml::attr(
            redefines = "maxUtilization",
            tbd_value = "maxUtilization not given in the public corpus",
            dimensionless
        )]
        pub max_utilization: f64,
    }

    /// SPI bus of the triple IMU (fault mode Drop: docs only).
    #[sysml::part]
    #[sysml::specializes(BusChannel)]
    #[derive(Debug, Clone, Copy)]
    pub struct SensorSpiBus {
        #[sysml::attr(
            redefines = "latency",
            tbd_value = "bus latency not given in the public corpus",
            unit = "s"
        )]
        pub latency: Quantity<f64>,
    }

    /// FMU to IO UART (fault modes Delay, Corrupt: docs only).
    #[sysml::part]
    #[sysml::specializes(BusChannel)]
    #[derive(Debug, Clone, Copy)]
    pub struct FmuIoUart {
        #[sysml::attr(
            redefines = "latency",
            tbd_value = "bus latency not given in the public corpus",
            unit = "s"
        )]
        pub latency: Quantity<f64>,
    }

    /// CAN-FD bus (fault modes Drop, Delay: docs only).
    #[sysml::part]
    #[sysml::specializes(BusChannel)]
    #[derive(Debug, Clone, Copy)]
    pub struct CanFdBus {
        #[sysml::attr(
            redefines = "latency",
            tbd_value = "bus latency not given in the public corpus",
            unit = "s"
        )]
        pub latency: Quantity<f64>,
    }

    /// Ethernet MAVLink link.
    #[sysml::part]
    #[sysml::specializes(BusChannel)]
    #[derive(Debug, Clone, Copy)]
    pub struct EthernetMavlink {
        #[sysml::attr(
            redefines = "latency",
            tbd_value = "bus latency not given in the public corpus",
            unit = "s"
        )]
        pub latency: Quantity<f64>,
    }

    /// ASIL C integrity level of `FmuFlightStack` (the builder gave no FTTI; it is an automatic TBD).
    #[sysml::requirement]
    #[sysml::safety_goal(asil = AsilC, safe_state = "")]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct FmuFlightStackIntegrity {}

    /// ASIL D integrity level of `Px4IoFailsafeMixer` (the builder gave no FTTI; it is an automatic TBD).
    #[sysml::requirement]
    #[sysml::safety_goal(asil = AsilD, safe_state = "")]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Px4IoFailsafeMixerIntegrity {}

    /// Flight stack on the FMU (ASIL C through `FmuFlightStackIntegrity`).
    /// Provenance: DS-012_FMUv6X_Standard.txt (STM32H753 FMU).
    #[sysml::part]
    #[sysml::specializes(SwPartition)]
    #[sysml::satisfy(req = FmuFlightStackIntegrity)]
    #[derive(Debug, Clone, Copy)]
    pub struct FmuFlightStack {
        #[sysml::port]
        pub actuator_cmd_out: ActuatorMotorsPort,
    }

    /// IO failsafe mixer on the IO MCU (ASIL D through `Px4IoFailsafeMixerIntegrity`).
    /// Provenance: DS-012_FMUv6X_Standard.txt (STM32F103 IO + FMU_SAFETY_SWITCH_IN).
    #[sysml::part]
    #[sysml::specializes(SwPartition)]
    #[sysml::satisfy(req = Px4IoFailsafeMixerIntegrity)]
    #[derive(Debug, Clone, Copy)]
    pub struct Px4IoFailsafeMixer {
        #[sysml::port]
        pub actuator_cmd_in: Conjugated<ActuatorMotorsPort>,
    }

    /// Cycle 1 hardware spine (no allocation yet, so `W001` on both ASIL partitions).
    #[sysml::part]
    #[sysml::connect(interface = ActuatorMotorsLink, name = "fmuToIoActuators", from = fmu_flight_stack.actuator_cmd_out, to = px4_io_failsafe_mixer.actuator_cmd_in)]
    #[derive(Debug, Clone, Copy)]
    pub struct Px4FmuV6xShallow {
        #[sysml::part]
        pub fmu_mcu: FmuMcu,
        #[sysml::part]
        pub io_mcu: IoMcu,
        #[sysml::part]
        pub sensor_spi_bus: SensorSpiBus,
        #[sysml::part]
        pub fmu_io_uart: FmuIoUart,
        #[sysml::part]
        pub can_fd_bus: CanFdBus,
        #[sysml::part]
        pub ethernet_mavlink: EthernetMavlink,
        #[sysml::part]
        pub fmu_flight_stack: FmuFlightStack,
        #[sysml::part]
        pub px4_io_failsafe_mixer: Px4IoFailsafeMixer,
    }
}

/// Cycle 4 (all four doc batches): three compute nodes, six partitions with their tasks, six
/// typed data links, the safety requirements and allocations.
#[sysml::package(name = "Px4Brownfield")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
#[sysml::import("SysmlStdSoftware::*")]
#[sysml::import("ISO26262Metadata::*")]
#[sysml::import("Px4Types::*")]
#[sysml::import("Px4Requirements::*")]
pub mod px4_brownfield {
    use super::px4_requirements::*;
    use super::px4_types::*;
    use super::*;
    use sysml_std::prelude::{
        AiComponent, BusChannel, ComputeNode, SafetyGuardrail, SwPartition, SwTask,
    };

    /// STM32H753 flight MCU (NuttX work queue; scheduling policy: docs only).
    #[sysml::part]
    #[sysml::specializes(ComputeNode)]
    #[derive(Debug, Clone, Copy)]
    pub struct FmuMcu {
        #[sysml::attr(redefines = "cores", default = 1, dimensionless)]
        pub cores: i64,
        #[sysml::attr(
            redefines = "maxUtilization",
            tbd_value = "maxUtilization not given in the public corpus",
            dimensionless
        )]
        pub max_utilization: f64,
    }

    /// STM32F103 IO MCU (bare-metal failsafe; scheduling policy: docs only).
    #[sysml::part]
    #[sysml::specializes(ComputeNode)]
    #[derive(Debug, Clone, Copy)]
    pub struct IoMcu {
        #[sysml::attr(redefines = "cores", default = 1, dimensionless)]
        pub cores: i64,
        #[sysml::attr(
            redefines = "maxUtilization",
            tbd_value = "maxUtilization not given in the public corpus",
            dimensionless
        )]
        pub max_utilization: f64,
    }

    /// Companion AI computer (Linux / ROS 2; scheduling policy: docs only).
    #[sysml::part]
    #[sysml::specializes(ComputeNode)]
    #[derive(Debug, Clone, Copy)]
    pub struct CompanionSoc {
        #[sysml::attr(redefines = "cores", default = 4, dimensionless)]
        pub cores: i64,
        #[sysml::attr(
            redefines = "maxUtilization",
            tbd_value = "maxUtilization not given in the public corpus",
            dimensionless
        )]
        pub max_utilization: f64,
    }

    /// SPI bus of the triple IMU (fault mode Drop: docs only).
    #[sysml::part]
    #[sysml::specializes(BusChannel)]
    #[derive(Debug, Clone, Copy)]
    pub struct SensorSpiBus {
        #[sysml::attr(
            redefines = "latency",
            tbd_value = "bus latency not given in the public corpus",
            unit = "s"
        )]
        pub latency: Quantity<f64>,
    }

    /// FMU to IO UART (fault modes Delay, Corrupt: docs only).
    #[sysml::part]
    #[sysml::specializes(BusChannel)]
    #[derive(Debug, Clone, Copy)]
    pub struct FmuIoUart {
        #[sysml::attr(
            redefines = "latency",
            tbd_value = "bus latency not given in the public corpus",
            unit = "s"
        )]
        pub latency: Quantity<f64>,
    }

    /// CAN-FD bus (fault modes Drop, Delay: docs only).
    #[sysml::part]
    #[sysml::specializes(BusChannel)]
    #[derive(Debug, Clone, Copy)]
    pub struct CanFdBus {
        #[sysml::attr(
            redefines = "latency",
            tbd_value = "bus latency not given in the public corpus",
            unit = "s"
        )]
        pub latency: Quantity<f64>,
    }

    /// uXRCE-DDS link to the companion computer (fault modes Drop, Delay: docs only).
    /// collision_prevention.md §CP_DELAY: "For external vision-based systems the sensor delay may be as high as 0.2s".
    #[sysml::part]
    #[sysml::specializes(BusChannel)]
    #[derive(Debug, Clone, Copy)]
    pub struct CompanionUxrceDdsLink {
        #[sysml::attr(redefines = "latency", default = 0.2, unit = "s")]
        pub latency: Quantity<f64>,
    }

    /// ASIL D integrity level of `CommanderSafetyMonitor` (the builder gave no FTTI; it is an automatic TBD).
    #[sysml::requirement]
    #[sysml::safety_goal(asil = AsilD, safe_state = "ReturnMode")]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct CommanderSafetyMonitorIntegrity {}

    /// ASIL C integrity level of `ImuSensorDriver` (the builder gave no FTTI; it is an automatic TBD).
    #[sysml::requirement]
    #[sysml::safety_goal(asil = AsilC, safe_state = "")]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct ImuSensorDriverIntegrity {}

    /// ASIL C integrity level of `Ekf2Estimator` (the builder gave no FTTI; it is an automatic TBD).
    #[sysml::requirement]
    #[sysml::safety_goal(asil = AsilC, safe_state = "")]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Ekf2EstimatorIntegrity {}

    /// ASIL C integrity level of `ControlAllocator` (the builder gave no FTTI; it is an automatic TBD).
    #[sysml::requirement]
    #[sysml::safety_goal(asil = AsilC, safe_state = "")]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct ControlAllocatorIntegrity {}

    /// ASIL D integrity level of `Px4IoFailsafeMixer` (the builder gave no FTTI; it is an automatic TBD).
    #[sysml::requirement]
    #[sysml::safety_goal(asil = AsilD, safe_state = "Disarmed")]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Px4IoFailsafeMixerIntegrity {}

    /// Obstacle detection and path planning on the companion computer (AI, QM: no integrity goal).
    /// Provenance: px4_systems_architecture.md (Companion/Mission Computer); path_planning_interface.md (companion planner);
    /// collision_prevention.md (external vision obstacle data, <= 200 ms delay); uxrce_dds.md (Micro-XRCE-DDS-Agent v2.x).
    #[sysml::part]
    #[sysml::specializes(AiComponent)]
    #[derive(Debug, Clone, Copy)]
    pub struct ObstacleAvoidanceAI {
        #[sysml::port]
        pub obstacle_map_out: ObstacleDistancePort,
        #[sysml::port]
        pub trajectory_out: TrajectorySetpointPort,
    }

    /// Documented 1 kHz sampling; WCET is not in the public corpus, so it stays a TBD.
    #[sysml::part]
    #[sysml::specializes(SwTask)]
    #[derive(Debug, Clone, Copy)]
    pub struct ImuSampleTask {
        #[sysml::attr(redefines = "period", default = 0.001, unit = "s")]
        pub period: Quantity<f64>,
        #[sysml::attr(
            redefines = "deadline",
            tbd_value = "deadline not given in the PX4 corpus",
            unit = "s"
        )]
        pub deadline: Quantity<f64>,
        #[sysml::attr(
            redefines = "wcet",
            tbd_value = "WCET not in the public PX4 corpus",
            unit = "s"
        )]
        pub wcet: Quantity<f64>,
    }

    /// IMU publish task at 250 Hz (architecture.md §Update Rates).
    #[sysml::part]
    #[sysml::specializes(SwTask)]
    #[derive(Debug, Clone, Copy)]
    pub struct ImuPublishTask {
        #[sysml::attr(redefines = "period", default = 0.004, unit = "s")]
        pub period: Quantity<f64>,
        #[sysml::attr(
            redefines = "deadline",
            tbd_value = "deadline not given in the PX4 corpus",
            unit = "s"
        )]
        pub deadline: Quantity<f64>,
        #[sysml::attr(
            redefines = "wcet",
            tbd_value = "WCET not in the public PX4 corpus",
            unit = "s"
        )]
        pub wcet: Quantity<f64>,
    }

    /// IMU sensor driver on the FMU (ASIL C through `ImuSensorDriverIntegrity`).
    /// Provenance: DS-012_FMUv6X_Standard.txt (ICM20602 / ISM330 / BMI088 triple SPI IMUs);
    /// architecture.md §Update Rates (1 kHz sample, 250 Hz publish).
    #[sysml::part]
    #[sysml::specializes(SwPartition)]
    #[sysml::satisfy(req = ImuSensorDriverIntegrity)]
    #[derive(Debug, Clone, Copy)]
    pub struct ImuSensorDriver {
        #[sysml::part]
        pub imu_sample: ImuSampleTask,
        #[sysml::part]
        pub imu_publish: ImuPublishTask,
        #[sysml::port]
        pub imu_out: SensorCombinedPort,
    }

    /// EKF2 state estimator on the FMU (ASIL C through `Ekf2EstimatorIntegrity`).
    /// Provenance: architecture.md §Flight Stack; uorb.md (shared-memory pub-sub).
    #[sysml::part]
    #[sysml::specializes(SwPartition)]
    #[sysml::satisfy(req = Ekf2EstimatorIntegrity)]
    #[derive(Debug, Clone, Copy)]
    pub struct Ekf2Estimator {
        #[sysml::port]
        pub imu_in: Conjugated<SensorCombinedPort>,
        #[sysml::port]
        pub vehicle_state_out: VehicleLocalPositionPort,
    }

    /// External companion / ROS 2 mode crash (flight_modes.md): the event that engages `ReturnMode`.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct ExternalModeCrash {}

    /// The companion's setpoints no longer reach the allocator; the vehicle flies home.
    #[sysml::action]
    pub fn reject_companion_setpoints(monitor: &mut CommanderSafetyMonitor) {
        monitor.companion_setpoints_accepted = false;
    }

    #[sysml::state(subject = CommanderSafetyMonitor)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum CommanderSafetyMonitorMode {
        #[sysml::initial]
        #[sysml::transition(on = ExternalModeCrash, to = ReturnMode)]
        Nominal,
        #[sysml::entry(reject_companion_setpoints(subject))]
        ReturnMode,
    }

    /// Commander safety monitor on the FMU: guardrail between the companion AI and the allocator
    /// (ASIL D through `CommanderSafetyMonitorIntegrity`, fallback `ReturnMode`).
    /// Provenance: architecture.md §Background Tasks (commander); flight_modes.md (ReturnMode fallback on ROS 2 crash);
    /// collision_prevention.md (velocity setpoint bounding & CP_GO_NO_DATA).
    #[sysml::part]
    #[sysml::specializes(SafetyGuardrail)]
    #[sysml::satisfy(req = ExternalModeFallbackReq, id = "PX4-SAFE-01")]
    #[sysml::satisfy(req = CollisionPreventionGuardrailReq, id = "PX4-SAFE-02")]
    #[sysml::satisfy(req = CommanderSafetyMonitorIntegrity)]
    #[sysml::exhibit(name = "mode", state = CommanderSafetyMonitorMode)]
    #[derive(Debug, Clone, Copy)]
    pub struct CommanderSafetyMonitor {
        #[sysml::attr(default = true)]
        pub companion_setpoints_accepted: bool,
        #[sysml::port]
        pub vehicle_state_in: Conjugated<VehicleLocalPositionPort>,
        #[sysml::port]
        pub obstacle_map_in: Conjugated<ObstacleDistancePort>,
        #[sysml::port]
        pub trajectory_in: Conjugated<TrajectorySetpointPort>,
        #[sysml::port]
        pub safe_setpoint_out: VehicleTorqueThrustSetpointPort,
    }

    /// Control allocation on the FMU (ASIL C through `ControlAllocatorIntegrity`).
    /// Provenance: control_allocation.md (torque/thrust -> actuator_motors); can_index.md (DroneCAN / Cyphal/CAN ESCs).
    #[sysml::part]
    #[sysml::specializes(SwPartition)]
    #[sysml::satisfy(req = ControlAllocatorIntegrity)]
    #[derive(Debug, Clone, Copy)]
    pub struct ControlAllocator {
        #[sysml::port]
        pub safe_setpoint_in: Conjugated<VehicleTorqueThrustSetpointPort>,
        #[sysml::port]
        pub actuator_cmd_out: ActuatorMotorsPort,
    }

    /// Safety switch or disarm input asserted (`FMU_SAFETY_SWITCH_IN`, pwm_limit.md): the event that disarms.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct SafetyDisarmInput {}

    /// The PWM outputs go to their disarmed value, whatever the FMU commands.
    #[sysml::action]
    pub fn disarm_outputs(mixer: &mut Px4IoFailsafeMixer) {
        mixer.outputs_armed = false;
    }

    #[sysml::state(subject = Px4IoFailsafeMixer)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Px4IoFailsafeMixerMode {
        #[sysml::initial]
        #[sysml::transition(on = SafetyDisarmInput, to = Disarmed)]
        Nominal,
        #[sysml::entry(disarm_outputs(subject))]
        Disarmed,
    }

    /// IO failsafe mixer on the IO MCU (ASIL D through `Px4IoFailsafeMixerIntegrity`, fallback `Disarmed`).
    /// Provenance: DS-012_FMUv6X_Standard.txt (STM32F103 IO + FMU_SAFETY_SWITCH_IN); pwm_limit.md (PWM_limit state machine disarm override).
    #[sysml::part]
    #[sysml::specializes(SwPartition)]
    #[sysml::satisfy(req = PwmLimitDisarmOverrideReq, id = "PX4-SAFE-03")]
    #[sysml::satisfy(req = Px4IoFailsafeMixerIntegrity)]
    #[sysml::exhibit(name = "mode", state = Px4IoFailsafeMixerMode)]
    #[derive(Debug, Clone, Copy)]
    pub struct Px4IoFailsafeMixer {
        #[sysml::attr(default = true)]
        pub outputs_armed: bool,
        #[sysml::port]
        pub actuator_cmd_in: Conjugated<ActuatorMotorsPort>,
    }

    /// Cycle 4 full brownfield architecture. Data links are typed; the buses that carry them are
    /// documented on the bus parts (the `over_bus` binding has no macro construct yet).
    #[sysml::part]
    #[sysml::connect(interface = SensorCombinedLink, name = "imuToEkf2", from = imu_sensor_driver.imu_out, to = ekf2_estimator.imu_in)]
    #[sysml::connect(interface = VehicleLocalPositionLink, name = "ekf2ToCommander", from = ekf2_estimator.vehicle_state_out, to = commander_safety_monitor.vehicle_state_in)]
    #[sysml::connect(interface = ObstacleDistanceLink, name = "aiObstaclesToCommander", from = obstacle_avoidance_ai.obstacle_map_out, to = commander_safety_monitor.obstacle_map_in)]
    #[sysml::connect(interface = TrajectorySetpointLink, name = "aiTrajectoryToCommander", from = obstacle_avoidance_ai.trajectory_out, to = commander_safety_monitor.trajectory_in)]
    #[sysml::connect(interface = VehicleTorqueThrustSetpointLink, name = "commanderToAllocator", from = commander_safety_monitor.safe_setpoint_out, to = control_allocator.safe_setpoint_in)]
    #[sysml::connect(interface = ActuatorMotorsLink, name = "allocatorToIoMixer", from = control_allocator.actuator_cmd_out, to = px4_io_failsafe_mixer.actuator_cmd_in)]
    #[sysml::allocate(name = "allocAiOnCompanion", from = obstacle_avoidance_ai, to = companion_soc)]
    #[sysml::allocate(name = "allocImuOnFmu", from = imu_sensor_driver, to = fmu_mcu)]
    #[sysml::allocate(name = "allocEkf2OnFmu", from = ekf2_estimator, to = fmu_mcu)]
    #[sysml::allocate(name = "allocCommanderOnFmu", from = commander_safety_monitor, to = fmu_mcu)]
    #[sysml::allocate(name = "allocAllocatorOnFmu", from = control_allocator, to = fmu_mcu)]
    #[sysml::allocate(name = "allocMixerOnIo", from = px4_io_failsafe_mixer, to = io_mcu)]
    #[derive(Debug, Clone, Copy)]
    pub struct Px4FmuV6xBrownfield {
        #[sysml::part]
        pub fmu_mcu: FmuMcu,
        #[sysml::part]
        pub io_mcu: IoMcu,
        #[sysml::part]
        pub companion_soc: CompanionSoc,
        #[sysml::part]
        pub sensor_spi_bus: SensorSpiBus,
        #[sysml::part]
        pub fmu_io_uart: FmuIoUart,
        #[sysml::part]
        pub can_fd_bus: CanFdBus,
        #[sysml::part]
        pub companion_uxrce_dds_link: CompanionUxrceDdsLink,
        #[sysml::part]
        pub obstacle_avoidance_ai: ObstacleAvoidanceAI,
        #[sysml::part]
        pub imu_sensor_driver: ImuSensorDriver,
        #[sysml::part]
        pub ekf2_estimator: Ekf2Estimator,
        #[sysml::part]
        pub commander_safety_monitor: CommanderSafetyMonitor,
        #[sysml::part]
        pub control_allocator: ControlAllocator,
        #[sysml::part]
        pub px4_io_failsafe_mixer: Px4IoFailsafeMixer,
    }
}

fn base_packages() -> Vec<sysml_dsl::ir::Package> {
    let mut pkgs = sysml_std::std_packages();
    pkgs.push(sysml_emit::iso26262_metadata_package());
    pkgs.push(px4_types::sysml_package());
    pkgs
}

/// Cycle 1 (shallow hardware spine) model: sysml-std + ISO 26262 metadata + types and the shallow
/// architecture. No requirements yet (the builder's Cycle 1 had none).
pub fn build_cycle1_model() -> Model {
    let mut pkgs = base_packages();
    pkgs.push(px4_shallow::sysml_package());
    Model::new(pkgs)
}

/// Cycle 4 (full brownfield) model: the base packages, the `PX4-SAFE-01..03` requirements and the
/// full brownfield architecture.
pub fn build_cycle4_model() -> Model {
    let mut pkgs = base_packages();
    pkgs.push(px4_requirements::sysml_package());
    pkgs.push(px4_brownfield::sysml_package());
    Model::new(pkgs)
}

sysml_emit::sysml_checks!(
    mod cycle1 = build_cycle1_model,
    allow("W001", "FmuFlightStack", "this first stage has no allocation yet"),
    allow("W001", "Px4IoFailsafeMixer", "this first stage has no allocation yet"),
);
sysml_emit::sysml_checks!(mod cycle4 = build_cycle4_model);
