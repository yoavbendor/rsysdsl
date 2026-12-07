package DefectDuplicateParts {
    private import ScalarValues::*;

    port def SignalPort {
        attribute voltage : Real default 5.0;
    }

    part def LeftSensor {
        attribute sampleRate : Real default 100.0;
        attribute accuracy : Real default 0.01;
        attribute powerW : Real default 0.5;
        port sig : SignalPort;
    }

    part def RightSensor {
        attribute sampleRate : Real default 100.0;
        attribute accuracy : Real default 0.01;
        attribute powerW : Real default 0.5;
        port sig : SignalPort;
    }

    part def SensorRig {
        part left : LeftSensor;
        part right : RightSensor;
    }
}
