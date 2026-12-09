package DiffDemo {
    doc /* Diff fixture: old revision. */
    private import ScalarValues::*;

    port def FuelPort {
        doc /* Fuel supply port. */
    }

    requirement def PowerReq {
        doc /* Engine power shall be at least 80 W. */
        attribute minPower : Real default 80.0 [W];
    }

    part def Engine {
        doc /* Combustion engine. */
        attribute mass : Real default 5.0 [kg];
        attribute power : Real default 100.0 [W];
        port fuelIn : FuelPort;
        satisfy requirement : PowerReq;
    }

    part def Wheel {
        doc /* Road wheel. */
        attribute diameter : Real default 0.6 [m];
    }

    part def Chassis {
        attribute mass : Real default 900.0 [kg];
    }

    part def Cooler {
        attribute mass : Real default 2.0 [kg];
    }

    part def Bracket {
        doc /* Mounting bracket. */
    }

    part def Car {
        part engine : Engine;
        part wheel : Wheel;
        port fuelPort : FuelPort;
        connection fuelLine connect fuelPort to engine.fuelIn;
    }

    part car : Car;
}
