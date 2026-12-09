package PumpLineModules {
    doc /* The module library: every module once, and named variants of modules. */
    private import ScalarValues::*;
    private import SI::*;

    port def FluidPort;

    part def BaseA {
        @SysmlStdProductLine::PlElement { role = "module"; }
        attribute mass : Real default 1.0 [kg] {
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
        port fluidOut : FluidPort;
        port auxIn : ~FluidPort;
    }

    part def BaseAVariantB :> BaseA {
        doc /* Base A for hot media: a heavier housing. */
        @SysmlStdProductLine::PlElement { role = "module_variant"; variantOf = "BaseA"; }
        attribute :>> mass default 1.3 [kg];
    }

    part def BaseB {
        @SysmlStdProductLine::PlElement { role = "module"; }
        attribute mass : Real default 2.0 [kg] {
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
        port inlet : ~FluidPort;
    }

    part def ModA {
        @SysmlStdProductLine::PlElement { role = "module"; }
        attribute mass : Real default 0.5 [kg] {
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
        port fluidOut : FluidPort;
    }

    part def ModAVariantX :> ModA {
        @SysmlStdProductLine::PlElement { role = "module_variant"; variantOf = "ModA"; }
        attribute :>> mass default 0.6 [kg];
    }

    part def ModB {
        @SysmlStdProductLine::PlElement { role = "module"; }
        attribute mass : Real default 0.3 [kg] {
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
    }

    part def ModC {
        @SysmlStdProductLine::PlElement { role = "module"; }
        attribute mass : Real default 0.2 [kg] {
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
    }
}

package PumpLineCore {
    doc /* The product core: the base modules every product has, wired once. */
    private import PumpLineModules::*;

    abstract part def PumpCore {
        @SysmlStdProductLine::PlElement { role = "core"; }
        part baseA : BaseA;
        part baseB : BaseB;
        connection connect baseA.fluidOut to baseB.inlet;
    }
}

package PumpLineFeatures {
    doc /* Product features: optional modules and their wiring to the core, written once. */
    private import PumpLineModules::*;
    private import PumpLineCore::*;

    abstract part def FeatA :> PumpCore {
        doc /* Feat A: auxiliary feed into Base A. */
        @SysmlStdProductLine::PlElement { role = "feature"; }
        part modA : ModA;
        connection connect modA.fluidOut to baseA.auxIn;
    }

    abstract part def FeatAVariantX :> FeatA {
        doc /* Feat A with the larger Mod A. */
        @SysmlStdProductLine::PlElement { role = "feature_variant"; variantOf = "FeatA"; }
        part : ModAVariantX :>> modA;
    }

    abstract part def FeatB :> PumpCore {
        doc /* Feat B: Mod B and two Mod C (one module, two named usages). */
        @SysmlStdProductLine::PlElement { role = "feature"; excludes = "FeatA"; }
        part modB : ModB;
        part modCLeft : ModC;
        part modCRight : ModC;
    }
}

package PumpLineProducts {
    doc /* Products: core + product features + the variants they pick (+ product-specific parts). */
    private import ScalarValues::*;
    private import SI::*;
    private import PumpLineModules::*;
    private import PumpLineCore::*;
    private import PumpLineFeatures::*;

    part def ApprovalSticker {
        doc /* A product-specific part: the regulatory approval sticker only Product A carries. */
        attribute mass : Real default 0.001 [kg] {
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
    }

    part def ProductA :> PumpCore, FeatA {
        @SysmlStdProductLine::PlElement { role = "product"; }
        part approvalSticker : ApprovalSticker;
    }

    part def ProductB :> PumpCore, FeatB {
        @SysmlStdProductLine::PlElement { role = "product"; }
        part : BaseAVariantB :>> baseA;
    }

    part def ProductC :> PumpCore, FeatAVariantX {
        @SysmlStdProductLine::PlElement { role = "product"; }
    }
}

library package SysmlStdBudget {
    doc /* Budget roles read by rsysdsl budget, trade-study and refute: an attribute contributes to a budget only through its role (mass, power, waste_heat, cost, latency, efficiency) or opts out with none, never by its name. */
    private import ScalarValues::*;

    metadata def BudgetRole {
        doc /* role: mass | power | waste_heat | cost | latency | efficiency | none. aggregate = true: the value is the total of the owning part including its subtree and replaces the subtree's contributions of that role. */
        attribute role : String;
        attribute aggregate : Boolean;
    }

    metadata def BudgetTotal {
        doc /* On a requirement attribute redefined in a satisfy usage: the attribute is the budget rollup total (role: mass | power | waste_heat | cost) of the satisfying part's subtree. */
        attribute role : String;
    }
}

library package SysmlStdProductLine {
    doc /* Product-line roles read by rsysdsl product-matrix, lint and view: modules (and module variants) build a product core; product features specialize the core with optional modules; a product specializes the core and the product features it has. */
    private import ScalarValues::*;

    metadata def PlElement {
        doc /* role: module | module_variant | core | feature | feature_variant | product. variantOf: the module or product feature a variant specializes. requires / excludes: space-separated product feature names. */
        attribute role : String;
        attribute variantOf : String;
        attribute requires : String;
        attribute excludes : String;
    }
}
