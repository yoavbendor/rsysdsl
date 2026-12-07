package DefectUnperformedAction {
    private import ScalarValues::*;

    action def CalibrateSensor {
        doc /* Periodic zero-point calibration routine. */
    }

    part def ImuModule {
        attribute bias : Real default 0.001;
    }

    part def FlightUnit {
        part imu : ImuModule;
    }
}
