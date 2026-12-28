library package CoSMAPackage {
    private import ISQ::*;
    private import SI::*;

    part def MassedComponent {
        doc /* Base physical component carrying mass and recursive subcomponents. */
        attribute mass :> ISQ::mass;
        part subcomponents[*] : MassedComponent;
    }

    abstract action def Operation;

    abstract action def Function;

    abstract part def LogicalComponent;

    abstract part def TechnicalComponent {
        attribute failureRate :> ISQ::frequency;
    }

    abstract part def HardwareComponent :> TechnicalComponent, MassedComponent;

    abstract part def PowerProvider :> HardwareComponent {
        attribute powerGenerated :> ISQ::power default 0 [W] {
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
    }

    abstract part def PowerConsumer :> HardwareComponent {
        attribute powerLoad :> ISQ::power;
    }

    abstract state def Phase;

    part def System :> MassedComponent;
}

package OperationsPackage {
    private import CoSMAPackage::*;

    action def ExecutePoweredDescentBurn :> Operation;

    action def MonitorDescentTelemetry :> Operation;

    action def PerformManualPiloting :> Operation;

    action def ExecuteLunarAscentBurn :> Operation;
}

package RequirementsPackage {
    private import SI::*;
    private import ISQ::*;
    private import ScalarValues::*;
    private import ModelingMetadata::*;

    requirement def <'HLR-R002'> LunarLanderSoftLandingRequirement {
        doc /* The Apollo 11 Mission shall achieve a soft landing of the crewed lunar lander on the lunar surface within the designated landing zone (Tranquility Base), by July 20, 1969. */
        @Rationale {
            text = "A soft and precise lunar landing is fundamental to the 'Go to Moon' goal and ensures the integrity of the lander and safety of the crew for surface operations and subsequent ascent.";
        }
        attribute actualVerticalVelocity :> ISQ::speed {
            @SysmlStdUnits::Unit { symbol = "m/s"; }
        }
        attribute maxVerticalVelocity :> ISQ::speed = 2 [m/s];
        attribute actualHorizontalVelocity :> ISQ::speed {
            @SysmlStdUnits::Unit { symbol = "m/s"; }
        }
        attribute maxHorizontalVelocity :> ISQ::speed = 0.5 [m/s];
        attribute actualLandingZoneDeviation :> ISQ::length {
            @SysmlStdUnits::Unit { symbol = "m"; }
        }
        attribute maxLandingZoneDeviation :> ISQ::length = 1000 [m];
        require constraint { (actualVerticalVelocity <= maxVerticalVelocity) and (actualHorizontalVelocity <= maxHorizontalVelocity) and (actualLandingZoneDeviation <= maxLandingZoneDeviation) }
    }

    requirement def <'CLR-R018'> LMDSThrottleableEngine {
        doc /* The LunarModuleDescentStage shall provide a main engine with a throttleable thrust range. */
        @Rationale {
            text = "A variable thrust is essential for the powered descent, allowing the crew to precisely control the rate of descent for a soft landing.";
        }
    }

    requirement def <'CLR-R050'> LMDSVelocityLimits {
        doc /* The LunarModuleDescentStage shall command thrust to ensure that at the moment of footpad touchdown, vertical velocity <= 3.05 m/s and horizontal velocity <= 1.22 m/s. */
        @Rationale {
            text = "These limits prevent structural damage to the ascent stage interface or a post-impact tip-over of the LM.";
        }
        attribute actualVerticalVelocity :> ISQ::speed {
            @SysmlStdUnits::Unit { symbol = "m/s"; }
        }
        attribute maxTouchdownVerticalVelocity :> ISQ::speed = 3.05 [m/s];
        attribute actualHorizontalVelocity :> ISQ::speed {
            @SysmlStdUnits::Unit { symbol = "m/s"; }
        }
        attribute maxTouchdownHorizontalVelocity :> ISQ::speed = 1.22 [m/s];
        require constraint { (actualVerticalVelocity <= maxTouchdownVerticalVelocity) and (actualHorizontalVelocity <= maxTouchdownHorizontalVelocity) }
    }

    requirement def <'CLR-R057'> DPSThrottlingRange {
        doc /* The lunar lander descent propulsion system shall provide throttleable thrust from 10% to 100% of maximum thrust. */
        @Rationale {
            text = "Throttling capability provides the fine control necessary to manage descent rate and fuel consumption during the lunar landing.";
        }
        attribute actualMinThrottlePercentage : Real = 10;
        attribute minRequiredThrottlePercentage : Real = 10;
        attribute actualMaxThrottlePercentage : Real = 100;
        attribute maxRequiredThrottlePercentage : Real = 100;
        require constraint { (actualMinThrottlePercentage <= minRequiredThrottlePercentage) and (actualMaxThrottlePercentage >= maxRequiredThrottlePercentage) }
    }

    requirement def <'CLR-R058'> LMASBurnDuration {
        doc /* The lunar lander ascent propulsion system shall achieve a burn duration of <= 400 seconds to insert the ascent stage into lunar orbit. */
        @Rationale {
            text = "A specific burn duration is required to ensure the ascent stage achieves the correct lunar orbit for rendezvous.";
        }
        attribute actualAscentBurnDuration :> ISQ::time {
            @SysmlStdUnits::Unit { symbol = "s"; }
        }
        attribute maxAscentBurnDuration :> ISQ::time = 400 [s];
        require constraint { actualAscentBurnDuration <= maxAscentBurnDuration }
    }
}

package FunctionsPackage {
    private import CoSMAPackage::*;
    private import OperationsPackage::*;
    private import ModelingMetadata::*;

    item def VehicleStatus {
        doc /* Represents the complete state of a vehicle system, including configuration, resources, and trajectory. */
    }

    action def SeparateLanderFromOrbiter :> Function {
        in dockedStatus : VehicleStatus;
        out separatedStatus : VehicleStatus;
        doc /* Separates the Lunar Module from the Command/Service Module in lunar orbit. */
    }

    action def ExecuteDescentBurn :> Function {
        in orbitStatus : VehicleStatus;
        out landedStatus : VehicleStatus;
        doc /* Fires the Descent Propulsion System to bring the Lunar Module safely to the lunar surface. */
        #refinement dependency ExecuteDescentBurn to OperationsPackage::ExecutePoweredDescentBurn;
    }

    action def ExecuteAscentBurn :> Function {
        in surfaceStatus : VehicleStatus;
        out orbitStatus : VehicleStatus;
        doc /* Fires the Ascent Propulsion System to lift the LM Ascent Stage off the lunar surface into orbit. */
        #refinement dependency ExecuteAscentBurn to OperationsPackage::ExecuteLunarAscentBurn;
    }
}

package LogicalComponentsPackage {
    private import CoSMAPackage::*;
    private import FunctionsPackage::*;

    part def Spacecraft :> LogicalComponent {
        doc /* The vehicles that travel to, operate at, and return from the Moon. */
        perform action separateLanderFromOrbiter : SeparateLanderFromOrbiter;
        perform action executeDescentBurn : ExecuteDescentBurn;
        perform action executeAscentBurn : ExecuteAscentBurn;
    }
}

package TechnicalPortsPackage {
    item def StructuralLoad {
        doc /* Represents the transfer of physical forces (compression, tension, torsion). */
    }

    item def CommandSignal {
        doc /* Represents a discrete command or electrical signal. */
    }

    item def TelemetryData {
        doc /* Represents a flow of vehicle health and status data. */
    }

    item def ElectricalPower {
        doc /* Represents a flow of electrical energy. */
    }

    port def LMStagingPort {
        doc /* A single definition for the Lunar Module staging port, viewed from the platform (Descent Stage). */
        inout item loads : StructuralLoad;
        out item commands : CommandSignal;
        out item powerAndData : ElectricalPower;
    }

    port def DockingPort {
        doc /* A symmetric port for docking, where flows can be bidirectional. */
        inout item loads : StructuralLoad;
        inout item power : ElectricalPower;
        inout item data : TelemetryData;
    }

    interface def LMStagingInterface {
        doc /* Defines the contract for the connection between the two stages of the Lunar Module. */
        end platform : LMStagingPort;
        end ascender : ~LMStagingPort;
    }

    interface def DockingInterface {
        doc /* Defines the contract for a symmetric docking connection between two vehicles. */
        end vehicle1 : DockingPort;
        end vehicle2 : DockingPort;
    }
}

package TechnicalComponentsPackage {
    private import CoSMAPackage::*;
    private import SI::*;
    private import ISQ::*;
    private import ScalarValues::*;
    private import LogicalComponentsPackage::*;
    private import TechnicalPortsPackage::*;
    private import RequirementsPackage::*;

    abstract part def FuelledComponent :> HardwareComponent {
        attribute propellantMass :> ISQ::mass;
        attribute dryMass :> ISQ::mass;
        attribute :>> mass = dryMass + propellantMass;
    }

    abstract part def PropelledSpacecraft :> FuelledComponent {
        attribute maxThrust :> ISQ::force;
        attribute specificImpulse :> ISQ::time;
    }

    part def LunarModuleDescentStage :> PropelledSpacecraft, PowerConsumer, PowerProvider {
        doc /* The lower portion of the Lunar Module, used for powered landing and as a launch platform for the ascent stage. */
        attribute :>> dryMass = 2100 [kg] {
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
        attribute :>> propellantMass = 8250 [kg] {
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
        attribute :>> maxThrust = 45000 [N];
        attribute :>> specificImpulse = 305 [s] {
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
        attribute :>> powerGenerated = 1500 [W];
        attribute :>> powerLoad = 1000 [W] {
            @SysmlStdBudget::BudgetRole { role = "power"; }
        }
        attribute :>> failureRate = 3.0E-6 [1/h];
        attribute minThrottlePercent : Real = 10;
        attribute maxThrottlePercent : Real = 100;
        attribute maxTouchdownVerticalVelocity :> ISQ::speed = 3.05 [m/s];
        attribute maxTouchdownHorizontalVelocity :> ISQ::speed = 1.22 [m/s];
        port upperStagePort : LMStagingPort;
        satisfy requirement : LMDSThrottleableEngine;
        satisfy requirement : LMDSVelocityLimits;
        satisfy requirement : DPSThrottlingRange;
    }

    part def LunarModuleAscentStage :> PropelledSpacecraft, PowerConsumer, PowerProvider {
        doc /* The upper portion of the Lunar Module, serving as the crew cabin and ascent vehicle. */
        attribute :>> dryMass = 2220 [kg] {
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
        attribute :>> propellantMass = 2370 [kg] {
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
        attribute :>> maxThrust = 16000 [N];
        attribute :>> specificImpulse = 311 [s] {
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
        attribute :>> powerGenerated = 1500 [W];
        attribute :>> powerLoad = 1200 [W] {
            @SysmlStdBudget::BudgetRole { role = "power"; }
        }
        attribute :>> failureRate = 2.5E-6 [1/h];
        port lowerStagePort : ~LMStagingPort;
        port dockingPort : DockingPort;
        satisfy requirement : LMASBurnDuration;
    }

    part def ApolloLunarModule :> HardwareComponent, PowerConsumer, PowerProvider {
        doc /* The two-stage vehicle that performed the lunar landing and ascent. */
        attribute :>> powerGenerated = lunarModuleDescentStage.powerGenerated + lunarModuleAscentStage.powerGenerated;
        attribute :>> powerLoad = lunarModuleDescentStage.powerLoad + lunarModuleAscentStage.powerLoad;
        part lunarModuleDescentStage : LunarModuleDescentStage;
        part lunarModuleAscentStage : LunarModuleAscentStage;
        interface lmInterstage : LMStagingInterface connect lunarModuleDescentStage.upperStagePort to lunarModuleAscentStage.lowerStagePort;
        satisfy requirement : LunarLanderSoftLandingRequirement;
    }

    individual part def 'LM-5' :> ApolloLunarModule {
        doc /* The concrete Apollo 11 Eagle (LM-5) flight article individual. */
    }

    part def ApolloSpacecraft :> System, Spacecraft {
        doc /* The Apollo spacecraft stack realizing the logical `Spacecraft` functions. */
        part lunarModule : ApolloLunarModule;
    }
}

package MissionPhasesPackage {
    private import SI::*;
    private import CoSMAPackage::*;
    private import OperationsPackage::*;
    private import TechnicalComponentsPackage::*;
    private import ISQ::*;

    item def PreparationPhaseCompletedNotification;

    item def LaunchPhaseCompletedNotification;

    item def LunarOrbitOpsDescentPrepCompletedNotification;

    item def TouchdownTelemetry {
        doc /* Typed touchdown telemetry payload evaluated directly by the SysML state machine guards. */
        attribute verticalVelocity :> ISQ::speed {
            @SysmlStdUnits::Unit { symbol = "m/s"; }
        }
        attribute horizontalVelocity :> ISQ::speed {
            @SysmlStdUnits::Unit { symbol = "m/s"; }
        }
    }

    item def LunarSurfaceOpsCompletedNotification;

    state def PoweredDescentPhase :> Phase {
        doc /* Powered Descent mission phase culminating in Eagle touchdown at Tranquility Base. */
        do action poweredDescentOperations {
            first start;
            then action executePoweredDescentBurn : ExecutePoweredDescentBurn;
            then action monitorDescentTelemetry : MonitorDescentTelemetry;
            then action performManualPiloting : PerformManualPiloting;
            then done;
        }
    }

    state def Apollo11MissionPhases {
        doc /*
            Executable Apollo 11 mission phase state machine with compiled SysML v2 guards.
            
            Notice: the landing vs. abort safety boundary is declared directly on the
            `PoweredDescent` transitions and compiled into both `.sysml` (`if ...`) and
            `step_with(&event, &subject)` — zero hidden `if` abort logic in the simulator!
        */
        ref part target : LunarModuleDescentStage;
        entry;
        then initial;
        state initial;
        state preparation;
        state launch;
        state lunarOrbitOps;
        state poweredDescent;
        state lunarSurfaceOps;
        state abortToLunarOrbit;
        state missionComplete;
        transition first initial then preparation;
        transition first preparation accept PreparationPhaseCompletedNotification then launch;
        transition first launch accept LaunchPhaseCompletedNotification then lunarOrbitOps;
        transition first lunarOrbitOps accept LunarOrbitOpsDescentPrepCompletedNotification then poweredDescent;
        transition first poweredDescent accept payload : TouchdownTelemetry if (payload.verticalVelocity <= target.maxTouchdownVerticalVelocity) and (payload.horizontalVelocity <= target.maxTouchdownHorizontalVelocity) then lunarSurfaceOps;
        transition first poweredDescent accept payload : TouchdownTelemetry if (payload.verticalVelocity > target.maxTouchdownVerticalVelocity) or (payload.horizontalVelocity > target.maxTouchdownHorizontalVelocity) then abortToLunarOrbit;
        transition first lunarSurfaceOps accept LunarSurfaceOpsCompletedNotification then missionComplete;
    }
}

package CalculationsPackage {
    private import ScalarValues::*;

    calc def totalStageMass {
        doc /* Computes total wet mass of a propelled stage from dry and propellant mass. */
        in dryMass : Real;
        in propellantMass : Real;
        return result : Real = dryMass + propellantMass;
    }

    calc def exhaustVelocity {
        doc /* Computes effective rocket exhaust velocity (m/s) from specific impulse (s). */
        in specificImpulseS : Real;
        return result : Real = specificImpulseS * 9.80665;
    }

    calc def ascentBurnDuration {
        doc /* Computes LM Ascent Stage orbital insertion burn duration (s) from modeled stage parameters (thrust in N). */
        in propellantMassKg : Real;
        in maxThrustN : Real;
        in specificImpulseS : Real;
        in burnFraction : Real;
        attribute ve = exhaustVelocity(specificImpulseS);
        attribute massFlowRate = maxThrustN / ve;
        attribute burnedPropellant = propellantMassKg * burnFraction;
        return result : Real = burnedPropellant / massFlowRate;
    }
}

package SystemSpecificationPackage {
    private import RequirementsPackage::*;
    private import TechnicalComponentsPackage::*;

    requirement apollo11PoweredDescentSpecification {
        doc /* Apollo 11 Powered Descent & Lunar Module requirements specification. */
        subject apolloSpacecraft : ApolloSpacecraft;
        requirement 'hlr-R002' : LunarLanderSoftLandingRequirement;
        requirement 'clr-R018' : LMDSThrottleableEngine;
        requirement 'clr-R050' : LMDSVelocityLimits;
        requirement 'clr-R057' : DPSThrottlingRange;
        requirement 'clr-R058' : LMASBurnDuration;
        satisfy 'hlr-R002' by apolloSpacecraft.lunarModule;
        satisfy 'clr-R018' by apolloSpacecraft.lunarModule.lunarModuleDescentStage;
        satisfy 'clr-R050' by apolloSpacecraft.lunarModule.lunarModuleDescentStage;
        satisfy 'clr-R057' by apolloSpacecraft.lunarModule.lunarModuleDescentStage;
        satisfy 'clr-R058' by apolloSpacecraft.lunarModule.lunarModuleAscentStage;
    }
}

library package SysmlStdBudget {
    doc /* Budget roles read by rsysdsl budget, trade-study and refute: an attribute contributes to a budget only through its role (mass, power, waste_heat, cost, latency, efficiency) or opts out with none, never by its name. */
    private import ScalarValues::*;

    metadata def BudgetRole {
        doc /* role: mass | power | waste_heat | cost | latency | efficiency | none. aggregate = true: the value is the total of the owning part including its subtree and replaces the subtree's contributions of that role. */
        attribute role : String;
        attribute aggregate : Boolean;
    }

    metadata def BudgetTotal {
        doc /* On a requirement attribute redefined in a satisfy usage: the attribute is the budget rollup total (role: mass | power | waste_heat | cost) of the satisfying part's subtree. */
        attribute role : String;
    }
}

library package SysmlStdUnits {
    doc /* The unit of an attribute that has no value yet: a value is written `= 2.0 [kg]`, an attribute still to be designed carries `@SysmlStdUnits::Unit { symbol = "kg"; }`. */
    private import ScalarValues::*;

    metadata def Unit {
        doc /* symbol: the unit as rsysdsl writes it in a `[unit]` suffix (kg, m/s, J/(kg*K)). */
        attribute symbol : String;
    }
}

// A crate checks this model with the line sysml_checks!
