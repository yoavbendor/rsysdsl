package Reqs {
    private import ScalarValues::*;
    private import SI::*;

    requirement def <'T-1'> Dummy {
        doc /* The tractor motor shall answer in time. */
        attribute limit : Real default 1.0 [s];
        attribute measured : Real default 0.5 [s];
        require constraint { measured <= limit }
    }
}

package Left {
    private import ScalarValues::*;
    private import SI::*;
    private import SysmlStdMechanics::*;

    requirement def <'L-1'> Timely {
        doc /* Answer in time. */
        attribute limit : Real default 1.0 [s];
        attribute measured : Real default 0.5 [s];
        require constraint { measured <= limit }
    }

    part def Motor :> PhysicalComponent {
        doc /* A small motor. */
        attribute :>> mass default 1.0 [kg];
        satisfy requirement : Timely;
    }
}

package Right {
    private import ScalarValues::*;
    private import SI::*;
    private import SysmlStdMechanics::*;

    requirement def <'R-1'> Timely {
        doc /* Answer in time; nothing satisfies this one. */
        attribute limit : Real default 1.0 [s];
        attribute measured : Real default 0.5 [s];
        require constraint { measured <= limit }
    }

    part def Motor :> PhysicalComponent {
        doc /* A big motor. */
        attribute :>> mass default 100.0 [kg];
    }
}

package Top {
    part def Plant {
        doc /* One small and one big motor. */
        part small : Left::Motor;
        part big : Right::Motor;
    }
}
