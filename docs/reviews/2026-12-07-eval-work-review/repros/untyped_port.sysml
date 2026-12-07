package U {
    doc /* Untyped ports everywhere. */
    part def A { doc /* a */ port p; }
    part def B { doc /* b */ port q; }
    part def Sys {
        doc /* sys */
        part a : A;
        part b : B;
        connect a.p to b.q;
    }
}
