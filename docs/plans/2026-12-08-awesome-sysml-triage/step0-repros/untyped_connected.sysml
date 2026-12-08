package UntypedConnected {
    private import ScalarValues::*;
    part def A {
        port p;
        attribute v : Real default 1.0 [V];
    }
    part def B {
        port q;
        attribute v : Real default 2.0 [V];
    }
    part def Sys {
        part a : A;
        part b : B;
        connect a.p to b.q;
    }
}
