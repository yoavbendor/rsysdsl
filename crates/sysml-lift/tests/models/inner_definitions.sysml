package House {
    private import ScalarValues::*;
    part def Bulb { attribute mass : Real = 100.0; }
    part def Lamp {
        enum def Mode { enum on; enum off; }
        port def Socket { in attribute volts : Real; }
        part def Bulb {
            part def Glass { attribute mass : Real = 3.0; }
            attribute mode : Mode = Mode::on;
            part glass : Glass;
        }
        action def Shine { in item bulb : Bulb; }
        part bulb : Bulb;
        port socket : ~Socket;
        satisfy requirement : Bright;
    }
    part def Lantern :> Lamp { part spare : Bulb; }
    part def Desk { part mine : Lamp::Bulb; part other : Bulb; part glass : Lamp::Bulb::Glass; }
    requirement def Bright { subject lamp : Lamp; }
}
package Shop {
    part shown : House::Lamp::Bulb;
}
