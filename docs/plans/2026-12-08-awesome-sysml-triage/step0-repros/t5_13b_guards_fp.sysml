package GuardsFP {
    private import ScalarValues::*;
    item def Sig {
        attribute a : Boolean;
        attribute b : Boolean;
    }
    state def M {
        entry; then idle;
        state idle;
        state busy;
        transition t1 first idle accept s : Sig if s.a and not s.b then busy;
        transition t2 first idle accept s : Sig if s.b then busy;
    }
}
