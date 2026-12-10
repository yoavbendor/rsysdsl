package PkgA {
    private import ScalarValues::*;
    requirement def MaxTempReq {
        doc /* A: satisfied by SysA. */
        attribute maxTemp : Real default 350.0;
    }
    part def Ctrl { }
    part def SysA {
        part ctrl : Ctrl;
        satisfy MaxTempReq by ctrl;
    }
}
package PkgB {
    private import ScalarValues::*;
    requirement def MaxTempReq {
        doc /* B: nothing satisfies this one. */
        attribute maxTemp : Real default 300.0;
    }
}
