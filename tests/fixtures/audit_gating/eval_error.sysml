package AuditGatingError {
    private import ScalarValues::*;
    private import SI::*;
    requirement def <'GATE-001'> HeaterPowerLimit {
        attribute maxPowerW : Real = 2000.0 [W];
        attribute ratedPowerW : Real = 1800.0 [W];
        require constraint { ratedPowerW <= maxPowerW }
    }
    // Grams are converted: 1.8 kg are less than 2.5 kg.
    requirement def <'GATE-002'> HeaterMass {
        attribute maxMass : Real = 2.5 [kg];
        attribute heaterMass : Real = 1800.0 [g];
        require constraint { heaterMass <= maxMass }
    }
    // The OMG validator accepts `°C` vs `K` (same dimension); the IR evaluator reports an `error`
    // because no factor converts one to the other.
    requirement def <'GATE-003'> HeaterTemperature {
        attribute maxTemperature : Real = 350.0 [K];
        attribute heaterTemperature : Real = 60.0 ['°C'];
        require constraint { heaterTemperature <= maxTemperature }
    }
    part def Heater {
        satisfy requirement : HeaterPowerLimit;
        satisfy requirement : HeaterMass;
        satisfy requirement : HeaterTemperature;
    }
}
