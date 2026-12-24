package Tank {
    private import ScalarValues::*;
    private import SI::*;

    part def Boiler {
        attribute temperature : Real {
            @SysmlStdUnits::Unit { symbol = "K"; }
        }
        attribute losses : Real {
            @SysmlStdUnits::Unit { symbol = "W/K"; }
        }
        attribute capacity : Real {
            @SysmlStdUnits::Unit { symbol = "J/K"; }
        }
        attribute patience : Real {
            @SysmlStdUnits::Unit { symbol = "s"; }
        }
        attribute isHot : Boolean;
    }

    calc def heating {
        doc /* The heater warms, the walls cool. */
        @LawMetadata::RateOf { feature = "Boiler::temperature"; }
        in boiler : Boiler;
        in power : Real;
        in room : Real;
        attribute loss = boiler.losses * (boiler.temperature - room);
        return result : Real = (power - loss) / boiler.capacity;
    }

    enum def Level {
        enum low;
        enum full;
    }

    item def KnobTurned {
        attribute 'to' : Level;
        attribute power : Real {
            @SysmlStdUnits::Unit { symbol = "s"; }
        }
    }

    action def Turn {
        in 'event' : KnobTurned;
        inout boiler : Boiler;
        doc /* `event` and `to` are words of SysML. */
        if 'event'.'to' == Level::full {
            assign boiler.patience := 'event'.power;
        } else {
            if 'event'.'to' == Level::low {
                assign boiler.patience := 0.0;
            }
        }
    }

    action def Check {
        inout boiler : Boiler;
        assign boiler.isHot := boiler.temperature > 350.0;
    }

    state def BoilerState {
        ref part target : Boiler;
        entry;
        then heating;
        state heating {
            do action check : Check {
                inout boiler = target;
            }
        }
        state ready;
        transition first heating accept after target.patience [s] if target.isHot then ready;
    }
}
