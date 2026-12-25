/* What the other models do not have, and ways to write it that come back in our own way. */
package Rare {
    private import ScalarValues::*;
    private import SI::*;

    attribute def Celsius;
    port def Plug;
    action def Start;
    action def Stop;
    item def Water;

    connection def Hose {
        end part source : Tank;
        end part sink : Tank;
        attribute width : Real;
    }

    interface def Cable {
        end one : Plug;
        end two : ~Plug;
    }

    requirement def Dry;
    requirement def Quiet;

    state def Mode {
        doc /* How it runs. */
        /* And why. */
        entry; then off;
        state off;
        state on {
            /* Loud. */
            entry action start : Start;
            do action stop : Stop;
        }
        transition off_on first off accept after 1.0 [s] then on;
        transition first on accept Water then off;
    }

    part def Tank;

    abstract part def Base {
        part tank : Tank;
        part tanks : Tank[*];
        item water : Water;
        connection hoses : Hose[*];
        requirement dry : Dry;
        attribute depth : Real;
    }

    part def Boat :> Base {
        /* Afloat. */
        attribute def Draft {
            attribute depth : Real;
        }
        enum def Colour {
            enum red;
            enum green;
        }
        part def Mast {
            attribute height : Real = 7.0;
        }
        part fore : Tank;
        :> tanks;
        part aft : Tank; :> tank; :> tanks;
        port shore : Plug;
        item bilge : Water;
        :> water;
        connection hose : Hose connect fore to aft;
        :> hoses;
        ref requirement stay : Dry;
        :> dry;
        attribute :>> depth = 2.0;
        depth2 : Real = 1.0;
        :>> depth = 3.0;
        #refinement dependency Boat to Base;
        verify requirement Dry;
        exhibit state mode : Mode;
        private attribute secret : Real = 1.0;
    }

    individual part def Ship1 :> Boat;

    part ship : Boat {
        /* The only one. */
        ref part owner : Base;
        individual part one : Ship1;
        part more : Tank {
            ref requirement calm : Quiet {
                doc /* No noise. */
                attribute limit : Real = 40.0;
            }
        }
        perform action begin : Start;
        flow of Water from fore to aft;
        timeslice trip {
            doc /* From port to port. */
            attribute days : Real = 3.0;
            part crew : Tank;
            perform action sail : Start;
            assert constraint { days > 2.0 }
            snapshot leave;
            then snapshot arrive {
                attribute late : Boolean = false;
            }
        }
        then timeslice rest;
    }

    requirement calm : Quiet {
        subject boat : Boat;
        requirement inner : Dry {
            attribute limit : Real = 1.0;
        }
        verify requirement Dry;
        satisfy requirement Quiet by ship;
    }

    calc def Half {
        in x : Real;
        return : Real = x / 2.0;
    }

    calc quarter : Half {
        in x;
        return r : Real;
    }

    analysis def Range {
        in fuel : Real;
        result : Real = fuel * 2.0;
    }

    analysis short : Range {
        :>> fuel = 1.0;
    }

    view def Table;

    view whole : Table;
}
