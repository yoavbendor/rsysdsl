package Oven {
    private import ScalarValues::*;
    private import SI::*;
    private import ISQ::*;

    item def DoorOpened {
        attribute angle : Real;
    }

    part def Oven {
        attribute temperature : Real default 20.0;
        attribute power : Real default 0.0;
    }

    action def Heat {
        inout oven : Oven;
        attribute step : Real = 0.5;
        then assign oven.power := 1.0 - step;
        then if oven.temperature > 200.0 {
            assign oven.power := 0.0;
            then send DoorOpened() to oven;
        } else {
            action more : Heat {
                inout oven = oven;
            }
        }
        then while oven.power > 0.0 {
            assign oven.power := oven.power - 0.1;
        } until oven.temperature > 250.0;
        then for i in 1 .. 3 {
            accept after 1.0 [s];
        }
        then accept d : DoorOpened;
    }

    action def Prepare {
        first start;
        then fork both;
        then heat;
        then light;
        action heat : Heat;
        action light;
        first heat then sync;
        join sync;
        then decide warm;
        if oven.temperature > 100.0 then done;
        else heat;
    }

    action def Beep;

    state def Baking {
        entry action {
            assign oven.power := 0.0;
        }
        then idle;
        state idle;
        state heating {
            entry Beep;
            do action heat : Heat;
            exit action {
                assign oven.power := 0.0;
                then action beep : Beep;
            }
        }
        state lit parallel {
            state lamp {
                entry;
                then off;
                state off;
                state on;
            }
            state fan;
        }
        transition first idle accept after 1.5 [s] then heating;
        transition first heating accept when oven.temperature > 220.0 if oven.power > 0.0 do Beep then idle;
        transition first heating accept at tEnd then idle;
        transition first heating accept d : DoorOpened if d.angle > 0.1 do action beep : Beep then idle;
        transition first lit accept DoorOpened do action {
            assign oven.power := 0.0;
        } then idle;
    }
}
