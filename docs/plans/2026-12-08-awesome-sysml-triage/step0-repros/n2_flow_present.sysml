package Fluid {
    doc /* Item used only as a flow payload. */
    item def Fuel { doc /* fuel */ }
    port def FuelPort { doc /* fuel port */ }
    part def Tank { doc /* tank */ port outp : FuelPort; }
    part def Engine { doc /* engine */ port inp : FuelPort; }
    part def Car {
        doc /* car */
        part tank : Tank;
        part engine : Engine;
        flow of Fuel from tank.outp to engine.inp;
    }
}
