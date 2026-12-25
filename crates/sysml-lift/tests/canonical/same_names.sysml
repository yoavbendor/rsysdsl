package Left {
    private import ScalarValues::*;

    enum def Mode {
        doc /* How fast. */
        enum slow;
        enum fast;
    }

    item def Beep {
        doc /* Said by a fan. */
        attribute volume : Real default 1.0;
    }

    port def Speaker {
        doc /* Where beeps leave. */
        out item beep : Beep;
    }

    interface def Wire {
        doc /* How beeps travel. */
        end 'from' : Speaker;
        end 'to' : ~Speaker;
    }

    calc def scale {
        doc /* More of it. */
        in x : Real;
        return result : Real = x * 1.0;
    }

    part def Fan {
        doc /* Moves air. */
        attribute speed : Real default 1.0;
    }

    action def Stop {
        inout fan : Fan;
        doc /* Changes the speed. */
        assign fan.speed := 1.0;
    }

    action def Spin {
        doc /* Turns. */
    }

    requirement def <'L-1'> Quiet {
        doc /* Is quiet. */
        subject 'subject' : Fan;
        attribute speed : Real default 1.0;
        attribute limit : Real default 2.0;
        require constraint { speed <= limit }
    }

    state def Running {
        doc /* What the fan does. */
        ref part target : Fan;
        entry;
        then off;
        state off;
        state on;
        transition first off accept Beep then on;
    }

    item def LoudBeep :> Right::Beep {
        doc /* A louder beep. */
    }

    port def Horn {
        doc /* Carries a beep. */
        out item beep : Right::Beep;
    }

    interface def Cable {
        doc /* Between two speakers. */
        end 'from' : Right::Speaker;
        end 'to' : ~Right::Speaker;
    }

    calc def double {
        doc /* Twice the scale. */
        in x : Real;
        return result : Real = Right::scale(x) * 2.0;
    }

    calc def sum {
        doc /* Both scales. */
        in x : Real;
        return result : Real = Right::scale(x) + scale(x);
    }

    action def Announce {
        inout fan : Right::Fan;
        in mode : Right::Mode;
        inout speaker : Occurrences::Occurrence;
        doc /* Sets the speed and says so. */
        assign fan.speed := Right::scale(1.0);
        then if mode == Right::Mode::fast {
            send new Right::Beep(volume = 3.0) to speaker;
        }
        then action stop : Right::Stop {
            inout fan = Announce::fan;
        }
    }

    requirement def <'L-2'> Silent :> Right::Quiet {
        doc /* A quieter one. */
        subject 'subject' : Right::Fan;
        attribute loudness : Real default 1.0;
        require constraint { loudness <= 2.0 }
    }

    state def Blowing {
        doc /* What the other fan does. */
        ref part target : Right::Fan;
        entry;
        then off;
        state off {
            entry action stop : Right::Stop {
                inout fan = target;
            }
        }
        state on;
        transition first off accept payload : Right::Beep do action stop : Right::Stop {
            inout fan = target;
        } then on;
    }

    verification def Listen {
        doc /* Looks at the other fan. */
        objective {
            verify requirement : Right::Quiet;
        }
    }

    action def SpinTwice {
        in fan : Right::Fan;
        doc /* Turns, then turns again. */
        action again : Right::Spin;
        first start;
        then action 'first' : Right::Spin;
        then done;
    }

    action def SpinFast :> Right::Spin {
        doc /* Moves more air. */
    }

    connection def Pair {
        doc /* Between two horns of the other kind. */
        end part one : Right::Fan;
        end part other : Fan;
    }

    part def QuietFan :> Right::Fan {
        doc /* A kind of the other fan. */
        satisfy requirement : Right::Quiet;
    }

    part def Cabinet {
        doc /* Fans of both packages. */
        attribute mode : Right::Mode default Right::Mode::fast;
        part theirs : Right::Fan;
        part many[*] : Right::Fan;
        part ours : Fan;
        port horn : Right::Speaker;
        port ear : ~Right::Speaker;
        item beep : Right::Beep;
        perform action spin : Right::Spin;
        interface wire : Right::Wire connect horn to ear;
        flow of Right::Beep from horn.beep to ear.beep;
    }
}

package Right {
    private import ScalarValues::*;

    enum def Mode {
        doc /* How fast. */
        enum slow;
        enum fast;
    }

    item def Beep {
        doc /* Said by a fan. */
        attribute volume : Real default 100.0;
    }

    port def Speaker {
        doc /* Where beeps leave. */
        out item beep : Beep;
    }

    interface def Wire {
        doc /* How beeps travel. */
        end 'from' : Speaker;
        end 'to' : ~Speaker;
    }

    calc def scale {
        doc /* More of it. */
        in x : Real;
        return result : Real = x * 100.0;
    }

    part def Fan {
        doc /* Moves air. */
        attribute speed : Real default 100.0;
    }

    action def Stop {
        inout fan : Fan;
        doc /* Changes the speed. */
        assign fan.speed := 100.0;
    }

    action def Spin {
        doc /* Turns. */
    }

    requirement def <'R-1'> Quiet {
        doc /* Is quiet. */
        subject 'subject' : Fan;
        attribute speed : Real default 1.0;
        attribute limit : Real default 2.0;
        require constraint { speed <= limit }
    }

    state def Running {
        doc /* What the fan does. */
        ref part target : Fan;
        entry;
        then off;
        state off;
        state on;
        transition first off accept Beep then on;
    }
}
