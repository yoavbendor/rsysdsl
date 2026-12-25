package Plant {
    private import ScalarValues::*;

    package Left {
        part def Tank {
            attribute level : Real = 1.0;
        }

        enum def Mode {
            enum slow;
            enum off;
        }

        calc def Drain {
            in tank : Tank;
            return : Real = tank.level * 2.0;
        }

        requirement def <'L-1'> Full {
            subject t : Tank;
            attribute level : Real = 1.0;
            require constraint { level > 0.5 }
        }

        state def Work {
            entry;
            then idle;
            state idle;
            state busy;
            transition first idle then busy;
        }

        item def Go {
            attribute n : Real;
        }
    }

    package Right {
        part def Tank {
            attribute level : Real default 50.0;
        }

        enum def Mode {
            enum fast;
            enum off;
        }

        calc def Drain {
            in tank : Tank;
            return : Real = tank.level * 100.0;
        }

        requirement def <'R-1'> Full {
            subject t : Tank;
            attribute level : Real = 1.0;
            require constraint { level > 0.5 }
        }

        state def Work {
            entry;
            then idle;
            state idle;
            state busy;
            transition first idle then busy;
        }

        item def Go {
            attribute n : Real;
        }

        part def Car;
    }

    part def Motor {
        attribute p : Real = 4.0;
    }

    part def Site {
        attribute mode : Right::Mode = Right::Mode::fast;
        attribute total : Real = Right::Drain(big);
        part small : Left::Tank;
        part big : Right::Tank {
            attribute :>> level = 60.0;
        }
        part motor : Motor;
        exhibit state work : Right::Work;
        satisfy requirement : Right::Full by big;
    }

    state def Control {
        entry;
        then a;
        state a;
        state b;
        transition first a accept Right::Go then b;
    }

    part site : Site;
}
