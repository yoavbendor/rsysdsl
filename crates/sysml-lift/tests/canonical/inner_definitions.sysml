package House {
    private import ScalarValues::*;

    part def Bulb {
        attribute mass : Real = 100.0;
    }

    part def Lamp {
        part bulb : LampBulb;
        port socket : ~LampSocket;
        satisfy requirement : Bright;
    }

    port def LampSocket {
        in attribute volts : Real;
    }

    part def LampBulb {
        attribute mode : LampMode = LampMode::on;
        part glass : LampBulbGlass;
    }

    part def LampBulbGlass {
        attribute mass : Real = 3.0;
    }

    action def LampShine {
        in bulb : LampBulb;
    }

    enum def LampMode {
        enum on;
        enum off;
    }

    part def Lantern :> Lamp {
        part spare : LampBulb;
    }

    part def Desk {
        part mine : LampBulb;
        part other : Bulb;
        part glass : LampBulbGlass;
    }

    requirement def Bright {
        subject lamp : Lamp;
    }
}

package Shop {
    part shown : House::LampBulb;
}
