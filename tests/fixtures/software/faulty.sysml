// One fault for each software/hardware rule of `rsysdsl lint`.
package RuleDemo {
    private import ScalarValues::*;
    private import SI::*;
    private import SysmlStdSoftware::*;
    private import ISO26262Metadata::*;

    item def Cmd :> SwData;
    port def CmdPort :> SwDataPort {
        out item payload : Cmd;
    }

    requirement def ActuatorIntegrity {
        @SafetyGoal { asil = "ASIL_D"; safeState = "Off"; }
    }
    requirement def LoggerIntegrity {
        @SafetyGoal { asil = "ASIL_B"; safeState = "Off"; }
    }

    part def VisionDetect :> SwTask {
        attribute :>> period = 0.01 [s];
        attribute :>> deadline = 12.0 [ms];
        attribute :>> wcet = 0.009 [s];
    }
    part def Vision :> AiComponent {
        part detect : VisionDetect;
        port cmdOut : CmdPort;
    }

    part def ActuatorDrive :> SwTask {
        attribute :>> period = 0.01 [s];
        attribute :>> deadline = 0.004 [s];
        attribute :>> wcet = 0.005 [s];
    }
    part def Actuator :> SwPartition {
        part drive : ActuatorDrive;
        port cmdIn : ~CmdPort;
        satisfy requirement : ActuatorIntegrity;
    }

    part def Logger :> SwPartition {
        satisfy requirement : LoggerIntegrity;
    }

    part def Ecu :> ComputeNode {
        attribute :>> cores = 1;
        attribute :>> maxUtilization = 0.5;
    }

    part def RuleDemoSystem {
        part vision : Vision;
        part actuator : Actuator;
        part logger : Logger;
        part ecu : Ecu;
        connection visionToActuator connect vision.cmdOut to actuator.cmdIn;
        allocation a1 allocate vision to ecu;
        allocation a2 allocate actuator to ecu;
    }
}
