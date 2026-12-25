package Mine {
    private import SI::*;
    part def PhysicalComponent :> SysmlStdMechanics::PhysicalComponent {
        attribute :>> mass default 7.0 [kg];
    }
    part def Plain :> SysmlStdMechanics::PhysicalComponent {
        attribute :>> mass default 5.0 [kg];
    }
    part def Plant {
        part a : PhysicalComponent;
        part b : Plain;
    }
}
