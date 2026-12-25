package Left {
    private import ScalarValues::*;
    calc def Scale { in x : Real; return : Real = x * 2.0; }
}
package Right {
    private import ScalarValues::*;
    calc def Scale { in x : Real; return : Real = x * 1000.0; }
    requirement def <'R-1'> Small {
        doc /* Right's Scale gives 1000, so this must fail. */
        attribute v : Real default 1.0;
        attribute limit : Real default 10.0;
        require constraint { Scale(v) <= limit }
    }
    requirement def <'R-2'> SmallQualified {
        doc /* The same, with the package named. */
        attribute v : Real default 1.0;
        attribute limit : Real default 10.0;
        require constraint { Right::Scale(v) <= limit }
    }
}
