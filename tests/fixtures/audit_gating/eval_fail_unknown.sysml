package AuditGatingReportOnly {
    private import ScalarValues::*;
    private import SI::*;
    requirement def <'GATE-101'> HeaterPowerLimit {
        attribute maxPowerW : Real = 2000.0 [W];
        attribute ratedPowerW : Real = 2400.0 [W];
        require constraint { ratedPowerW <= maxPowerW }
    }
    requirement def <'GATE-102'> HeaterSurfaceTemp {
        attribute maxSurfaceTemp : Real = 330.0 [K];
        attribute measuredSurfaceTemp : Real [K];
        require constraint { measuredSurfaceTemp <= maxSurfaceTemp }
    }
    part def Heater {
        satisfy requirement : HeaterPowerLimit;
        satisfy requirement : HeaterSurfaceTemp;
    }
}
