package DefectUnconnectedPorts {
    private import ScalarValues::*;

    item def PowerFlow {
        attribute watts : Real default 12.0;
    }

    port def PowerOutPort {
        out item pwr : PowerFlow;
    }

    part def SupplyUnit {
        port pOut : PowerOutPort;
    }

    part def LoadUnit {
        port pIn : ~PowerOutPort;
    }

    part def PowerAssembly {
        part supply : SupplyUnit;
        part load : LoadUnit;
    }
}
