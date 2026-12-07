package DefectUnresolvedTypo {
    private import ScalarValues::*;

    abstract part def PumpPlatform {
        attribute ratedFlow : Real default 2.5;
    }

    part def BoosterPump :> PumpPlatfrom {
        attribute boostPressure : Real default 4.0;
    }
}
