library package Types {
    doc /* A library of types. */
    private import ScalarValues::*;
    private import SI::*;

    enum def Mode {
        doc /* How it works. */
        enum Idle;
        enum Busy;
    }

    attribute def Weight {
        doc /* A weight with its limit. */
        attribute limit : Real default 10.0 [kg];
    }

    abstract attribute def Basis;

    attribute def Heavy :> Weight;

    flow def Air {
        doc /* Warm air. */
        attribute rate : Real default 1.0 [kg/s];
    }

    abstract flow def Stream;

    flow def HotAir :> Air;

    metadata def Origin {
        doc /* Who wrote it. */
        attribute source : String default "sheet";
    }

    abstract metadata def Note;

    metadata def Author :> Origin;

    view def Plan {
        doc /* What to draw. */
    }

    abstract view def Drawing;

    view def Detail :> Plan;
}

package Machine {
    doc /* The machine. */
    private import ScalarValues::*;
    private import SI::*;
    private import Types::*;
    private import ISO26262Metadata::*;
    private import ModelingMetadata::*;

    item def Data {
        doc /* One message. */
        attribute size : Real default 8.0;
    }

    abstract item def Anything;

    item def Picture :> Data;

    port def DataPort {
        doc /* Where data goes out. */
        out item data : Data;
        in item ack : Data;
        attribute rate : Real default 5.0 [1/s];
    }

    abstract port def AnyPort;

    port def PicturePort :> DataPort {
        out item :>> data : Picture;
    }

    port def BothWays {
        inout item both : Data;
    }

    interface def Cable {
        doc /* A cable. */
        attribute length : Real default 2.0 [m];
        end a : DataPort;
        end b : ~DataPort;
    }

    abstract interface def AnyCable;

    interface def LongCable :> Cable;

    connection def Joint {
        doc /* A joint. */
        end part left : Node;
        end part right : Node;
        attribute force : Real default 3.0 [N];
    }

    abstract connection def AnyJoint;

    connection def Weld :> Joint;

    part def Node {
        doc /* A node. */
        attribute mass : Real default 2.0 [kg] {
            doc /* It weighs this. */
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
        out attribute speed : Real default 1.0 [m/s];
        private attribute hidden : Real default 1.0 [m];
        attribute level : Real default 0.0;
        attribute open : Real {
            @TbdMetadata::TBD {
                category = "value";
                reason = "not measured";
                owner = "Kim";
                resolveBy = "preliminary";
            }
            @SysmlStdUnits::Unit { symbol = "K"; }
        }
        attribute unitless : Real default 4.0 {
            @TbdMetadata::TBD {
                category = "unit";
                reason = "which unit?";
                resolveBy = "detailed";
            }
        }
        attribute strange : Real default 4.0 [CustomUnitMetadata::blink] {
            @TbdMetadata::TBD {
                category = "custom_unit";
                reason = "counted by eye";
                resolveBy = "detailed";
            }
        }
        attribute isOn : Boolean default true;
        attribute plainTrue : Boolean default true;
        attribute plainFalse : Boolean default false;
        attribute total : Real {
            @SysmlStdUnits::Unit { symbol = "kg"; }
            @SysmlStdBudget::BudgetRole { role = "mass"; aggregate = true; }
        }
        port sends[1..2] : DataPort {
            doc /* Here data leaves. */
        }
        port takes : ~DataPort;
    }

    abstract part def AnyNode {
        @TbdMetadata::TBD {
            category = "element";
            reason = "which kinds?";
            resolveBy = "detailed";
        }
    }

    individual part def FirstNode :> Node {
        attribute : Real :>> mass default 3.0 [kg];
        port :>> sends;
        port :>> takes : ~DataPort;
    }

    part def Pair {
        doc /* Two nodes. */
        @FMEA {
            failureMode = "stops";
            effect = "no data";
            severity = 7;
            'occurrence' = 3;
            detection = 2;
            rpn = 42;
            asil = "ASIL_B";
        }
        @AsilDecomposition {
            goal = "M-4";
            leftPart = "Node";
            leftAsil = "ASIL_B";
            rightPart = "Node";
            rightAsil = "ASIL_A";
        }
        part 'first' : Node {
            doc /* The first one. */
        }
        part second : Node;
        part morning : Node {
            timeslice morning : Node {
                doc /* In the morning. */
            }
        }
        part launch : Node {
            snapshot launch : Node;
        }
        perform action : Go;
        connection connect second.sends to 'first'.takes;
        interface wire : Cable connect 'first'.sends to second.takes;
        connection connect 'first'.sends to second.takes {
            @TbdMetadata::TBD {
                category = "channel";
                reason = "plug is open";
                resolveBy = "detailed";
            }
        }
        flow stream : Air of Data from 'first'.sends to second.takes;
        flow of Data from 'first'.sends to second.takes;
        bind 'first'.mass = second.mass;
        allocate 'first' to second;
        exhibit state nodemodeState : NodeMode;
        assert satisfy requirement : Light by 'first' {
            attribute :>> actual = Pair::'first'.mass;
            attribute :>> 'all' = Pair::second.mass;
        }
        assert satisfy requirement : Safe by 'first';
        assert satisfy requirement : Lighter by 'first';
        assert satisfy requirement : Undecided by 'first';
        assert satisfy requirement : Seen by 'first';
        assert not satisfy requirement : Fast by second;
    }

    part def NewPair :> Pair {
        part 'first' : FirstNode :>> 'first';
    }

    variation part def Choice :> Node {
        doc /* One of two. */
        variant part plain : Node;
        variant part firstNode : FirstNode;
        variant part Other : Node;
    }

    part bench : Node {
        doc /* The one on the table. */
    }

    part spare : Node;

    flow of Data from bench.sends to bench.takes;

    allocate bench to spare;

    requirement def <'M-1'> Light {
        doc /* It is light. */
        @Rationale {
            text = "sheet, line 1";
        }
        subject theNode : Node;
        attribute limit : Real default 5.0 [kg];
        attribute actual : Real default 0.0 [kg];
        attribute 'all' : Real default 0.0 [kg];
        attribute priority : Real default 1;
        require constraint { (actual <= limit) and ('all' <= limit) }
    }

    requirement def <'M-2'> Fast {
        subject theNode : Node;
        assume constraint { theNode.isOn }
        require constraint { theNode.speed >= 0.5 [m/s] }
    }

    requirement def Lighter :> Light;

    requirement def <'M-5'> Undecided {
        @TbdMetadata::TBD {
            category = "element";
            reason = "how loud?";
            resolveBy = "detailed";
        }
        subject theNode : Node;
    }

    requirement def <'M-3'> Seen {
        doc /* To be seen from outside: `speed`. */
        subject theNode : Node;
    }

    concern def Visible {
        doc /* Someone has to see it. */
    }

    requirement def <'M-4'> Safe {
        doc /* It must not fall. */
        @SafetyGoal {
            asil = "ASIL_C";
            safeState = "on the floor";
            fttiMs = 200;
        }
        subject theNode : Node;
        require constraint { theNode.speed < 9.0 [m/s] }
    }

    verification def TryLight {
        doc /*
            It is tried out.
            `Light` is verified by `mass`.
        */
        subject theNode : Node;
        objective {
            verify requirement : Light;
            verify requirement : Fast;
        }
        return :>> verdict = VerificationCases::PassIf(theNode.mass < 5.0 [kg] and theNode.isOn);
    }

    analysis def Margin {
        doc /* It is looked at. */
        subject theNode : Node;
        assert constraint { 1.0 < 2.0 and true }
    }

    calc def twice {
        doc /* Twice as much. */
        in m : Real;
        in 'by' : Real;
        attribute d = m * 'by';
        return result : Real = d + m;
    }

    calc def every {
        in x : Real;
        in y : Real;
        return result : Real = if x > 1.0e-2 and not (y < 2.0) ? RealFunctions::sqrt(RealFunctions::abs(x)) + RealFunctions::min(x, y) - RealFunctions::max(x, y) * RealFunctions::floor(x) / RealFunctions::round(y) else TrigFunctions::sin(x) + TrigFunctions::cos(x) + TrigFunctions::tan(x) + RealFunctions::'^'(x, 2.0) + again(x);
    }

    calc def again {
        in x : Real;
        return result : Real = x;
    }

    action def Go {
        inout n : Node;
        doc /* It goes. */
        first start;
        then assign n.level := 2.0;
        then action look;
        then done;
    }

    action def Halt {
        inout n : Node;
        assign n.level := 0.0;
    }

    state def NodeMode {
        doc /* What a node does. */
        ref part target : Node;
        entry;
        then Off;
        state Off {
            entry action halt : Halt {
                inout n = target;
            }
            exit action go : Go {
                inout n = target;
            }
        }
        state On {
            do action go : Go {
                inout n = target;
            }
        }
        transition first Off accept payload : Data if payload.size > 1.0 and target.mass > 1.0 [kg] do action go : Go {
            inout n = target;
        } then On;
        transition first On accept after 2.0 [s] then Off;
        transition first Off accept when target.mass > 3.0 [kg] then On;
    }

    view wall : Plan {
        doc /* The plan on the wall. */
    }

    package Inside {
        doc /* What is inside. */
        private import ScalarValues::*;
        private import SI::*;

        part def Helper {
            doc /* Helps. */
            attribute gain : Real default 2.0;
        }
    }
}

package Line {
    doc /* A line of products. */
    private import ScalarValues::*;
    private import SI::*;

    part def Base {
        @SysmlStdProductLine::PlElement { role = "core"; }
        attribute mass : Real default 1.0 [kg];
    }

    part def Motor {
        @SysmlStdProductLine::PlElement { role = "module"; }
    }

    part def BigMotor :> Motor {
        @SysmlStdProductLine::PlElement { role = "module_variant"; variantOf = "Motor"; }
    }

    part def Light {
        @SysmlStdProductLine::PlElement { role = "feature"; }
    }

    part def Fancy {
        @SysmlStdProductLine::PlElement { role = "feature"; requires = "Light"; excludes = "Plain"; }
    }

    part def Plain {
        @SysmlStdProductLine::PlElement { role = "feature"; }
    }

    part def Cheap :> Base, Light, Plain {
        @SysmlStdProductLine::PlElement { role = "product"; }
    }
}

package Words {
    doc /* Names that are words of SysML. */
    private import ScalarValues::*;
    private import SI::*;

    enum def Side {
        enum Left;
        enum Right;
    }

    item def Go {
        attribute 'to' : Real default 1.0;
    }

    part def Door {
        attribute 'exit' : Real default 1.0;
        attribute hold : ISQ::DurationValue default 2.0 [s];
        attribute side : Side default Side::Right;
        attribute 'event' : Real default 1.0;
        attribute target : Real default 1.0;
        attribute later : Real default 3.0 [s];
        attribute wide : Boolean default 'exit' > 0.5 and not (hold > 9.0 [s]);
        exhibit state swingState : Swing;
    }

    part def House {
        attribute 'entry' : Real default door.'exit' * 2.0;
        part door : Door;
    }

    action def Move {
        inout d : Door;
        assign d.'exit' := d.'exit' + 1.0;
    }

    action def Rest {
        inout d : Door;
        assign d.'exit' := 0.0;
    }

    state def Swing {
        ref part target : Door;
        entry;
        then Shut;
        state Shut {
            entry action rest : Rest {
                inout d = target;
            }
            do action move : Move {
                inout d = target;
            }
            exit action : Move {
                inout d = target;
            }
        }
        state Open {
            entry action move : Words::Move {
                inout d = target;
            }
            exit action rest : Rest {
                inout d = target;
            }
        }
        transition first Shut accept payload : Go if payload.'to' > target.'exit' or target.hold > 1.0 [s] then Open;
        transition first Open accept after target.hold do action rest : Rest {
            inout d = target;
        } then Shut;
        transition first Open accept when target.'exit' > 5.0 then Shut;
        transition first Open accept when RealFunctions::sqrt(target.hold) > 90.0 and target.side == Words::Side::Left then Shut;
        transition first Open accept when target.'event' > 90.0 and target.target > 90.0 then Shut;
    }

    package Deep {
        private import ScalarValues::*;
        private import SI::*;

        calc def half {
            in x : Real;
            return result : Real = x / 2.0;
        }

        part def Lamp {
            attribute wait : ISQ::DurationValue default 1.0 [s];
            attribute glow : Real default half(3.0);
            exhibit state blinkState : Blink;
        }

        action def Dim {
            inout l : Lamp;
            assign l.glow := 0.0;
        }

        state def Blink {
            ref part target : Lamp;
            entry;
            then On;
            state On {
                entry action dim : Dim {
                    inout l = target;
                }
            }
            state Off;
            transition first On accept after target.wait then Off;
        }
    }
}
