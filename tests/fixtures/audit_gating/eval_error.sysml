package AuditGatingError {
    private import ScalarValues::*;
    private import SI::*;
    requirement def <'GATE-001'> HeaterPowerLimit {
        attribute maxPowerW : Real = 2000.0 [W];
        attribute ratedPowerW : Real = 1800.0 [W];
        require constraint { ratedPowerW <= maxPowerW }
    }
    // The OMG validator accepts `g` vs `kg` (same dimension); the IR evaluator reports an
    // `error` because values are never scale-converted (the compiled code compares raw numbers).
    requirement def <'GATE-002'> HeaterMass {
        attribute maxMass : Real = 2.5 [kg];
        attribute heaterMass : Real = 1800.0 [g];
        require constraint { heaterMass <= maxMass }
    }
    part def Heater {
        satisfy requirement : HeaterPowerLimit;
        satisfy requirement : HeaterMass;
    }
}
