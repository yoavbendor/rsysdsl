package DiffDemo {
    doc /* Diff fixture: new revision. */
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
        attribute mass : Real default 6.0 [kg];
        attribute power : Real default 100.0 [W];
        port fuelIn : FuelPort;
        satisfy requirement : PowerReq;
    }

    part def Wheel {
        doc /* Road wheel. */
        attribute diameter : Real default 0.6 [m];
    }

    part def Chassis {
        doc /* Steel ladder frame. */
        attribute mass : Real default 900.0 [kg];
    }

    part def Heatsink {
        attribute mass : Real default 2.5 [kg];
    }

    part def MountBracket {
        doc /* Mounting bracket. */
    }

    part def Battery {
        attribute capacity : Real default 40.0 [Wh];
    }

    part def Car {
        part engine : Engine;
        part wheel : Wheel;
        part battery : Battery;
    }

    part car : Car;
}
