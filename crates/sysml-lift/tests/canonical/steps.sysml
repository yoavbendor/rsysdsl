package Steps {
    private import ScalarValues::*;

    action def Turn {
        in angle : Real;
    }

    action def Tidy {
        action left : Turn {
            in angle = 1.0;
        }
        then merge again;
        then decide;
    }

    part def Lamp {
        perform action glow[2] : Turn :> begin :>> old {
            doc /* Slowly. */
            in angle = 1.0;
        }
        perform a.b;
        exhibit state mode : Mode;
    }

    state def Mode {
        doc /* On or off. */
        entry action warm : Turn;
        then off;
        do Turn;
        state off;
        state on {
            doc /* Bright. */
            do action burn : Turn ::> other.burn;
        }
        transition go first off do action spin : Turn ::> other.spin then on;
        transition back first on accept d : Door then off;
    }
}
