package Lamp {
    metadata def SafetyGoal {
        attribute asil;
        attribute safeState;
        attribute fttiMs;
    }
    state def Mode {
        entry; then lit;
        state lit;
        state dark;
        transition first lit then dark;
        transition first dark then lit;
    }
    requirement def <'R-1'> MaxMass {
        doc /* The lamp weighs at most two units. */
        attribute mass;
        attribute limit = 2.0;
        require constraint { mass <= limit }
    }
    requirement def <'R-2'> Dark {
        doc /* Without power the lamp is dark. */
        @SafetyGoal { asil = "ASIL_B"; safeState = "dark"; fttiMs = 100; }
        attribute seconds;
        require constraint { seconds <= 1.0 }
    }
    part def Lamp {
        attribute weight = 1.5;
        attribute delay = 0.5;
        exhibit state mode : Mode;
        satisfy requirement light : MaxMass { attribute :>> mass = weight; }
        satisfy requirement : Dark { attribute :>> seconds = delay; }
    }
}
