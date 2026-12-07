package DefectOrphanReq {
    private import ScalarValues::*;

    requirement def MaxTempReq {
        doc /* Operating temperature must stay below 350 K. */
        attribute maxTemp : Real default 350.0;
    }

    part def ThermalController {
        attribute measuredTemp : Real default 320.0;
    }

    part def SystemContext {
        part ctrl : ThermalController;
    }
}
