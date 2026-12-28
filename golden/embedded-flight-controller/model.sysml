library package ISO26262Metadata {
    doc /* ISO 26262 functional safety metadata definitions (@SafetyGoal, @FMEA, @AsilDecomposition). */
    private import ScalarValues::*;

    metadata def SafetyGoal {
        doc /* ISO 26262-3 top-level safety goal metadata. */
        attribute asil : String;
        attribute safeState : String;
        attribute fttiMs : Integer[0..1];
    }

    metadata def FMEA {
        doc /* ISO 26262 / ARP4761 Failure Modes and Effects Analysis entry. */
        attribute failureMode : String;
        attribute effect : String;
        attribute severity : Integer;
        attribute 'occurrence' : Integer;
        attribute detection : Integer;
        attribute rpn : Integer;
        attribute asil : String;
    }

    metadata def AsilDecomposition {
        doc /* ISO 26262-9 Clause 5 verified ASIL decomposition witness. */
        attribute goal : String;
        attribute leftPart : String;
        attribute leftAsil : String;
        attribute rightPart : String;
        attribute rightAsil : String;
    }
}

package EmbeddedFlightController {
    private import ISO26262Metadata::*;
    private import ScalarValues::*;
    private import ISQ::*;
    private import SI::*;

    requirement def <'SG-001'> PreventUncommandedThrust {
        doc /*
            Top-level ISO 26262 ASIL-D safety goal: prevent uncommanded thrust by closing
            propellant cutoff valves within the 50 ms (0.050 s) Fault Tolerant Time Interval (FTTI).
        */
        @SafetyGoal {
            asil = "ASIL_D";
            safeState = "SafeCutoff";
            fttiMs = 50;
        }
        attribute maxFttiS : Real default 0.050 [s];
        attribute actualCutoffLatencyS : Real default 0.018 [s];
        require constraint { actualCutoffLatencyS <= maxFttiS }
    }

    item def ValveCutoffCommand {
        doc /* Valve cutoff command transmitted over the dual-channel actuator bus. */
        attribute closeValve : Real default 1.0;
    }

    item def FaultSensorTelemetry {
        doc /* Telemetry event emitted by the independent monitor when thrust exceeds safe limits. */
        attribute detectedOverthrustS : Real default 0.0 [s];
    }

    port def ActuatorCommandPort {
        doc /* Directed actuator command port. */
        out item cmd : ValveCutoffCommand;
    }

    interface def ActuatorBusInterface {
        doc /* Typed interface binding an actuator driver to its valve cutoff receiver. */
        end driver : ActuatorCommandPort;
        end valveReceiver : ~ActuatorCommandPort;
    }

    part def PrimaryControlChannel {
        doc /* Primary flight control channel (ASIL B(D)) — independent from `MonitorChannel`. */
        @FMEA {
            failureMode = "SpuriousThrottleHigh";
            effect = "UncommandedThrust";
            severity = 10;
            'occurrence' = 2;
            detection = 3;
            rpn = 60;
            asil = "ASIL_B";
        }
        attribute reactionTimeS : Real default 0.012 [s] {
            @SysmlStdBudget::BudgetRole { role = "latency"; }
        }
        port cmdOut : ActuatorCommandPort;
    }

    part def MonitorChannel {
        doc /* Independent hardware/software monitor channel (ASIL B(D)) — independent from `PrimaryControlChannel`. */
        @FMEA {
            failureMode = "WatchdogLatchStuck";
            effect = "DelayedSafeCutoff";
            severity = 9;
            'occurrence' = 1;
            detection = 2;
            rpn = 18;
            asil = "ASIL_B";
        }
        attribute tripLatencyS : Real default 0.006 [s] {
            @SysmlStdBudget::BudgetRole { role = "latency"; }
        }
        port cutoffIn : ~ActuatorCommandPort;
    }

    part def FlightControllerAssembly {
        doc /*
            Dual-channel ASIL-D flight controller assembly proving ISO 26262-9 ASIL D -> B(D) + B(D)
            decomposition with compile-time independence witnesses.
        */
        @AsilDecomposition {
            goal = "SG-001";
            leftPart = "PrimaryControlChannel";
            leftAsil = "ASIL_B";
            rightPart = "MonitorChannel";
            rightAsil = "ASIL_B";
        }
        attribute maxAllowedFaultDurationS : Real default 0.050 [s] {
            doc /* A limit (fault-tolerant time interval), not a stage latency. */
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
        attribute thrustEnabled : Boolean default true {
            doc /* Fuel valve command: closed from the safe cutoff on. */
        }
        part primary : PrimaryControlChannel;
        part monitor : MonitorChannel;
        interface primaryToMonitorCutoffLink : ActuatorBusInterface connect primary.cmdOut to monitor.cutoffIn;
        satisfy requirement : PreventUncommandedThrust;
    }

    action def CutThrust {
        inout controller : FlightControllerAssembly;
        doc /* Close the fuel valve. */
        assign controller.thrustEnabled := false;
    }

    state def ControllerMode {
        doc /* Guarded `#![no_std]` controller safety state machine. */
        ref part target : FlightControllerAssembly;
        entry;
        then nominal;
        state nominal;
        state safeCutoff {
            entry action cutThrust : CutThrust {
                inout controller = target;
            }
        }
        transition first nominal accept payload : FaultSensorTelemetry if payload.detectedOverthrustS > target.maxAllowedFaultDurationS then safeCutoff;
    }

    calc def cutoffMarginS {
        doc /* Pure modeled calculation: remaining FTTI safety margin (s). */
        in maxFttiS : Real;
        in actualLatencyS : Real;
        return result : Real = maxFttiS - actualLatencyS;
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

// A crate checks this model with the line sysml_checks!
