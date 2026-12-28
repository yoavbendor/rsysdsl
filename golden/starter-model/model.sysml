package StarterArchitecture {
    private import ScalarValues::*;
    private import SI::*;
    private import ModelingMetadata::*;

    item def TempReading {
        doc /* Temperature telemetry sample sent from the sensor to the controller. */
        attribute temperature : Real default 295.0 [K];
    }

    item def CoolingCommand {
        doc /* Cooling command sent from the controller to the thermal actuator. */
        attribute targetCoolingPower : Real default 0.0 [W];
    }

    port def TempSensorPort {
        doc /* Directed telemetry output port (connect to `Conjugated<TempSensorPort>`). */
        out item reading : TempReading;
    }

    port def ActuatorCmdPort {
        doc /* Directed actuator command port (connect to `Conjugated<ActuatorCmdPort>`). */
        out item command : CoolingCommand;
    }

    interface def SensorBus {
        doc /* Typed interface between temperature sensor and controller. */
        end source : TempSensorPort;
        end sink : ~TempSensorPort;
    }

    interface def ActuatorBus {
        doc /* Typed interface between controller and cooling actuator. */
        end source : ActuatorCmdPort;
        end sink : ~ActuatorCmdPort;
    }

    requirement def <'SYS-REQ-001'> MaxOperatingTemperature {
        doc /* Requirement with explicit document provenance and a compiled constraint. */
        @Rationale {
            text = "Source: Thermal Control Concept v1.0, Section 3.2 (max operating temperature 350 K)";
        }
        attribute maxTempK : Real default 350.0 [K];
        attribute measuredTempK : Real default 310.0 [K];
        require constraint { measuredTempK <= maxTempK }
    }

    part def TemperatureSensor {
        doc /* Temperature sensing subsystem (Visio box 1). */
        attribute sampleRate : Real default 10.0 [Hz];
        port telemetryOut : TempSensorPort;
    }

    part def ThermalController {
        doc /* Thermal control unit subsystem (Visio box 2). */
        attribute controlPeriod : Real default 0.05 [s];
        port telemetryIn : ~TempSensorPort;
        port cmdOut : ActuatorCmdPort;
    }

    part def CoolingActuator {
        doc /* Active cooling actuator subsystem (Visio box 3). */
        attribute maxCoolingPower : Real default 250.0 [W];
        port cmdIn : ~ActuatorCmdPort;
    }

    part def StarterThermalSystem {
        doc /* Top-level system context composing all subsystems and Visio arrows for IBD rendering. */
        part sensor : TemperatureSensor;
        part controller : ThermalController;
        part actuator : CoolingActuator;
        interface sensorToController : SensorBus connect sensor.telemetryOut to controller.telemetryIn;
        interface controllerToActuator : ActuatorBus connect controller.cmdOut to actuator.cmdIn;
        satisfy requirement : MaxOperatingTemperature;
    }
}

// A crate checks this model with the line sysml_checks!
