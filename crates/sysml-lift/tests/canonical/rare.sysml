package Rare {
    comment /* What the other models do not have, and ways to write it that come back in our own way. */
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
        doc /*
            How it runs.
            And why.
        */
        entry;
        then off;
        state off;
        state on {
            doc /* Loud. */
            entry action start : Start;
            do action stop : Stop;
        }
        transition off_on first off accept after 1.0 [s] then on;
        transition first on accept Water then off;
    }

    part def Tank;

    abstract part def Base {
        attribute depth : Real;
        part tank : Tank;
        part tanks[*] : Tank;
        item water : Water;
        connection hoses[*] : Hose;
        requirement dry : Dry;
    }

    part def Boat :> Base {
        comment /* Afloat. */
        attribute :>> depth = 2.0;
        depth2 : Real = 1.0;
        :>> depth = 3.0;
        private attribute secret : Real = 1.0;
        part fore : Tank :> tanks;
        part aft : Tank :> tank, tanks;
        port shore : Plug;
        item bilge : Water :> water;
        connection hose : Hose :> hoses connect fore to aft;
        exhibit state mode : Mode;
        ref requirement stay : Dry :> dry;
        verify Dry;
        #refinement dependency Boat to Base;
    }

    part def BoatMast {
        attribute height : Real = 7.0;
    }

    attribute def BoatDraft {
        attribute depth : Real;
    }

    enum def BoatColour {
        enum red;
        enum green;
    }

    individual part def Ship1 :> Boat;

    part ship : Boat {
        comment /* The only one. */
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
            assert constraint { days > 2.0 }
            attribute days : Real = 3.0;
            part crew : Tank;
            perform action sail : Start;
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
        satisfy Quiet by ship;
        verify Dry;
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
