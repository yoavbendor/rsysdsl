package Probe {
    private import ScalarValues::*;
    private import SI::*;

    abstract metadata def Risk {
        doc /* How bad. */
        attribute level : Real = 1.0;
    }

    metadata def <stream> StreamMetadata :> SemanticMetadata {
        ref :>> baseType = streams meta SysML::Usage;
    }

    attribute def Mass {
        attribute unit : Real {
            attribute factor : Real = 2.0;
        }
    }

    attribute kilo : Real {
        attribute prefix : Real = 1000.0;
        attribute name : String = "k";
    }

    item def Signal {
        attribute level : Real {
            attribute noise : Real = 0.1;
        }
    }

    port def Eth {
        out item tx : Signal;
        in item rx : Signal;
        attribute speed : Real[1] default 1.0;
        attribute mode : Real {
            attribute sub : Real = 1.0;
        }
    }

    port def Fast :> Eth {
        attribute lanes : Integer;
    }

    interface def Cable {
        attribute delay : Real {
            attribute jitter : Real = 0.5;
        }
        end a : Eth;
        end b : ~Eth;
    }

    connection def Drive {
        end part one : Motor;
        end part two : Motor;
        attribute ratio : Real = 3.0;
    }

    flow def Stream {
        attribute rate : Real;
    }

    flow def Quick :> Stream {
        attribute more : Real = 2.0 {
            attribute deep : Real = 1.0;
        }
    }

    abstract flow streams : Stream[0..*] nonunique;

    attribute parsec : Real;

    attribute far : Real = 3.0 [parsec];

    calc def Log {
        in x : Real {
            doc /* The number. */
        }
        return : Real = x;
    }

    calc ln : Log {
        in x;
        return r : Real;
    }

    calc low : Log {
        in x : Real[0..1] default 2.0;
        return r : Real[1];
    }

    analysis def Load {
        in weight : Real default 7.0 [kg] {
            doc /* With the crew. */
        }
        limit : Real = 9.0;
    }

    analysis heavy : Load {
        :>> weight = 5.0;
        highest : Real[1] :>> limit = 3.0;
    }

    requirement def MaxMass {
        attribute limit : Real = 5.0 {
            attribute margin : Real = 1.0;
        }
    }

    view overview : Views::Table {
        doc /* All of it. */
    }

    part def Motor {
        attribute power : Real = 5.0 {
            attribute peak : Real = 7.0 {
                attribute time : Real = 1.0;
            }
        }
        port eth : Eth;
        port other : Eth;
        port third :> other;
        port back : ~Eth;
    }

    abstract part def Plant {
        doc /* A plant. */
        part one : Motor;
        part two : Motor {
            attribute :>> power {
                attribute peak2 : Real = 1.0;
            }
            port :>> eth {
                :>> speed = 5.0;
            }
        }
        port spare : Eth;
        port gate : Eth {
            :>> speed = 4.0;
            attribute own : Real = 1.0;
        }
        perform action begin : Start;
        abstract connection drives[0..*] nonunique : Drive :> connections;
        connection d1 : Drive connect one to two {
            doc /* Mechanical. */
            :>> ratio = 4.0;
        }
        interface c1 : Cable connect one.eth to two.back {
            attribute :>> delay = 2.0;
            :>> delay = 3.0;
            attribute extra : Real = 1.0;
        }
        interface connect one.other to two.other {
            doc /* plain */
        }
        connection d4 : Drive connect two ::> one to one ::> two;
        connection d5 : Drive connect one ::> one to two;
        connection : Drive connect (one ::> one, two ::> two, 'third one' ::> one.other);
        connection connect (one, two, two.other);
        connection d2[2] : Drive connect one to two;
        abstract flow quicks : Quick[0..*] :> streams;
        #stream flow f1 : Quick of Signal from one.eth.tx to two.eth.rx {
            doc /* First. */
            :>> rate = 4.0;
            attribute extra : Real = 2.0;
        }
        flow f2 of Signal from one.eth.tx to two.eth.rx;
        satisfy requirement heavy : MaxMass;
    }

    part def Site :> Plant {
        port :>> gate : Fast;
        port :>> spare : Fast {
            :>> lanes = 2;
        }
        perform action start : Start;
        perform action go :> start;
        perform action twice[2] : Start :>> begin {
            doc /* Two times. */
            in x = 2.0;
        }
        perform action blink {
            doc /* On, then off. */
            first start;
            then action on : Start;
            action off;
            then done;
        }
        perform action count {
            doc /* To three. */
            attribute n : Integer = 0;
            then while n < 3 {
                assign n := n + 1;
            }
        }
        perform action wait {
            action on : Start;
        }
    }

    part def Rover :> Plant {
        @Risk;
        @Risk {
            level = 2.0;
        }
        @ModelingMetadata::Rationale {
            text = "It is light.";
        }
        part wheel : Motor {
            @Risk {
                level = 3.0;
            }
        }
        part mast : Motor;
    }

    abstract view def Table {
        doc /* Rows. */
    }

    view def Wide :> Table;

    action def Start {
        in x : Real;
    }

    action def Launch {
        action fuel[1..*] : Start {
            doc /* Slowly. */
            in x = 4.0;
        }
        action ignite {
            doc /* All at once. */
            first start;
            then action spark : Start;
            then done;
        }
    }

    action def Land {
        first start;
        then action down : Start;
        action rest;
    }

    part plant : Site {
        connection d3 : Drive connect one to two {
            :>> ratio = 9.0;
        }
        snapshot :>> done : Site {
            attribute tick : Real = 1.0;
        }
        timeslice early[2] :>> phase : Site;
    }
}
