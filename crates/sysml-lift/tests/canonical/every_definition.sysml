package Everything {
    doc /* The whole. */
    comment note /* A comment. */
    private import ScalarValues::*;
    private import SI::*;
    private import ISQ::*;

    abstract item def Thing {
        doc /* T. */
        attribute m : Real = 1.0;
    }

    item def Stone :> Thing {
        doc /* S. */
        attribute :>> m = 2.0;
    }

    enum def Mode {
        doc /* Modes. */
        enum day;
        enum night;
    }

    abstract port def Base {
        doc /* B. */
        in item a : Stone;
        item loose : Stone;
        out item what;
    }

    port def Hole :> Base {
        doc /* H. */
        out item b[2] : Stone {
            doc /* One. */
        }
        inout item c : Stone;
        in item :>> a : Stone;
        attribute w : Real = 1.0;
    }

    abstract interface def Link0 {
        doc /* L0. */
        end x : Hole;
        end y : ~Hole;
    }

    interface def Link :> Link0 {
        doc /* L. */
        attribute g : Real = 1.0;
        end x[1] : Hole;
        end y[0..1] : ~Hole;
    }

    part def Box {
        doc /* Box. */
        comment /* In it. */
        attribute big : Boolean = true;
        attribute max : Real = 2.0;
        port h : Hole {
            doc /* P. */
        }
        port back : ~Hole;
    }

    part def Lid :> Box {
        doc /* Lid. */
        port :>> h;
    }

    requirement def Limit {
        doc /* R. */
        subject b : Box;
        attribute v : Real = 3.0;
    }

    abstract requirement def Limit2 :> Limit {
        doc /* R2. */
        assume constraint { v > 1.0 }
        require constraint { v < 9.0 }
    }

    requirement def Space {
        doc /* Sp. */
        subject r : Room;
    }

    satisfy requirement whole : Limit by box {
        attribute :>> v = 2.5;
    }

    satisfy requirement : Limit by box;

    allocation total allocate box to lid;

    part box[2] : Box {
        doc /* The box. */
        comment inside /* Inside. */
        attribute :>> big = false;
    }

    ref part lid : Lid = box {
        doc /* The lid. */
    }

    abstract action def Go {
        in s : Stone;
        out r : Stone;
        inout q : Stone;
        doc /* Go. */
    }

    action def Go2 :> Go {
        doc /* Go2. */
    }

    action def Wait {
        doc /* Nothing yet. */
    }

    state def Run {
        doc /* Run. */
        entry;
        then off;
        state off {
            doc /* Off. */
        }
        state on {
            doc /* On. */
            entry action wait : Wait;
            do action wait2 : Wait;
            exit action wait3 : Wait;
        }
        transition up first off accept payload : Stone do action wait : Wait then on {
            doc /* Up. */
        }
        transition down first on accept after 5.0 [s] if true then off;
    }

    abstract state def Run2 :> Run {
        doc /* Run2. */
    }

    verification def Check {
        doc /* V. */
        subject b : Box;
        objective {
            verify requirement : Limit;
        }
    }

    calc def Sum {
        doc /* C. */
        in a : Real;
        in b : Real[1..*];
        return s : Real = a + 1.0;
    }

    calc total2 : Sum {
        doc /* CU. */
        in a = 1.0;
    }

    analysis def An {
        doc /* A. */
        subject b : Box;
        in t : Real = 1.0;
    }

    analysis run1 : An {
        doc /* AU. */
        subject b : Box;
        in t : Real = 2.0;
    }

    part def Room {
        doc /* Room. */
        ref part b1[1..*] ordered : Box {
            doc /* b1. */
        }
        part b2 : Box;
        in item supply[2] : Stone {
            doc /* sup. */
        }
        out item waste : Stone;
        interface l : Link connect b2.h to b2.back {
            doc /* il. */
        }
        connection connect b2.h to b2.back;
        bind b1.max = b2.max;
        binding same bind b1.big = b2.big;
        allocation al allocate b1 to b2 {
            doc /* Here. */
        }
        allocate b2 to b1;
        exhibit state run : Run {
            doc /* E. */
        }
        assert satisfy requirement : Space;
        verify Limit;
    }
}
