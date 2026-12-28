package PowerToolsModules {
    doc /* The module library. */
    private import ScalarValues::*;
    private import SI::*;

    port def DcPowerPort {
        doc /* DC power from the pack. */
    }

    port def ShaftPort {
        doc /* A rotating shaft. */
    }

    port def SignalPort {
        doc /* A logic-level command or status line. */
    }

    part def BatteryPack {
        doc /* Slide-on 18V lithium-ion pack, 2 Ah. */
        @SysmlStdProductLine::PlElement { role = "module"; }
        attribute mass : Real default 0.40 [kg] {
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
        attribute energyCapacity : Real default 129600.0 [J];
        port powerOut : DcPowerPort;
    }

    part def BatteryPack5Ah :> BatteryPack {
        doc /* The 5 Ah pack: more runtime for the saw, heavier. */
        @SysmlStdProductLine::PlElement { role = "module_variant"; variantOf = "BatteryPack"; }
        attribute :>> mass default 0.65 [kg];
        attribute :>> energyCapacity default 324000.0 [J];
    }

    part def MotorController {
        doc /* Three-phase MOSFET inverter and tool MCU on one board. */
        @SysmlStdProductLine::PlElement { role = "module"; }
        attribute mass : Real default 0.08 [kg] {
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
        attribute overcurrentLimit : Real default 30.0 [A];
        port powerIn : ~DcPowerPort;
        port motorDrive : DcPowerPort;
        port triggerIn : ~SignalPort;
        port sensorIn : ~SignalPort;
        port guardIn : ~SignalPort;
    }

    part def BrushlessMotor {
        doc /* Brushless outer-rotor spindle motor. */
        @SysmlStdProductLine::PlElement { role = "module"; }
        attribute mass : Real default 0.45 [kg] {
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
        attribute ratedPower : Real default 500.0 [W];
        port powerIn : ~DcPowerPort;
        port shaftOut : ShaftPort;
    }

    part def BrushlessMotorHighPower :> BrushlessMotor {
        doc /* The high-power winding for the saw and the hammer drill. */
        @SysmlStdProductLine::PlElement { role = "module_variant"; variantOf = "BrushlessMotor"; }
        attribute :>> mass default 0.62 [kg];
        attribute :>> ratedPower default 1100.0 [W];
    }

    part def TriggerSwitch {
        doc /* Variable-speed trigger switch with forward/reverse. */
        @SysmlStdProductLine::PlElement { role = "module"; }
        attribute mass : Real default 0.03 [kg] {
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
        port cmdOut : SignalPort;
    }

    part def TemperatureSensor {
        doc /* NTC thermistor on the motor winding. */
        @SysmlStdProductLine::PlElement { role = "module"; }
        attribute mass : Real default 0.005 [kg] {
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
        attribute maxMeasurableTemp : Real default 423.15 [K];
        port readingOut : SignalPort;
    }

    part def PlanetaryGearbox {
        doc /* Two-speed planetary gearbox. */
        @SysmlStdProductLine::PlElement { role = "module"; }
        attribute mass : Real default 0.30 [kg] {
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
        attribute gearRatio : Real default 18.0;
        port shaftIn : ~ShaftPort;
        port shaftOut : ShaftPort;
    }

    part def PlanetaryGearboxMetal :> PlanetaryGearbox {
        doc /* The all-metal gearbox of the hammer drill. */
        @SysmlStdProductLine::PlElement { role = "module_variant"; variantOf = "PlanetaryGearbox"; }
        attribute :>> mass default 0.42 [kg];
    }

    part def KeylessChuck {
        doc /* 13 mm keyless chuck. */
        @SysmlStdProductLine::PlElement { role = "module"; }
        attribute mass : Real default 0.25 [kg] {
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
        attribute capacity : Real default 0.013 [m];
        port shaftIn : ~ShaftPort;
    }

    part def HammerClutch {
        doc /* Ratchet hammer clutch between gearbox and chuck. */
        @SysmlStdProductLine::PlElement { role = "module"; }
        attribute mass : Real default 0.12 [kg] {
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
        attribute impactEnergy : Real default 0.0003 [J];
    }

    part def ImpactAnvil {
        doc /* Rotary anvil hammer for tangential impacts. */
        @SysmlStdProductLine::PlElement { role = "module"; }
        attribute mass : Real default 0.42 [kg] {
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
        attribute impactRate : Real default 55.0 [Hz];
        port shaftIn : ~ShaftPort;
    }

    part def BladeArbor {
        doc /* 165 mm blade arbor. */
        @SysmlStdProductLine::PlElement { role = "module"; }
        attribute mass : Real default 0.48 [kg] {
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
        attribute bladeDiameter : Real default 0.165 [m];
        port shaftIn : ~ShaftPort;
    }

    part def GuardInterlock {
        doc /* Blade-guard interlock switch gating spin-up. */
        @SysmlStdProductLine::PlElement { role = "module"; }
        attribute mass : Real default 0.04 [kg] {
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
        attribute cutoffLatency : Real default 0.012 [s];
        port statusOut : SignalPort;
    }

    part def LedWorkLight {
        doc /* LED work light. */
        @SysmlStdProductLine::PlElement { role = "module"; }
        attribute mass : Real default 0.01 [kg] {
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
        port powerIn : ~DcPowerPort;
    }
}

package PowerToolsCore {
    doc /* The product core: the cordless platform every tool has. */
    private import PowerToolsModules::*;

    abstract part def CordlessPlatform {
        doc /* The cordless platform: pack, controller, motor, trigger and winding sensor, wired once. */
        @SysmlStdProductLine::PlElement { role = "core"; }
        part battery : BatteryPack;
        part controller : MotorController;
        part motor : BrushlessMotor;
        part trigger : TriggerSwitch;
        part tempSensor : TemperatureSensor;
        connection connect battery.powerOut to controller.powerIn;
        connection connect controller.motorDrive to motor.powerIn;
        connection connect trigger.cmdOut to controller.triggerIn;
        connection connect tempSensor.readingOut to controller.sensorIn;
    }
}

package PowerToolsFeatures {
    doc /* Product features: what a tool can do, delivered by optional modules wired to the core once. */
    private import PowerToolsModules::*;
    private import PowerToolsCore::*;

    abstract part def Drilling :> CordlessPlatform {
        doc /* Drilling and screw driving: gearbox and chuck on the motor shaft. */
        @SysmlStdProductLine::PlElement { role = "feature"; excludes = "Impact Cutting"; }
        part gearbox : PlanetaryGearbox;
        part chuck : KeylessChuck;
        connection connect motor.shaftOut to gearbox.shaftIn;
        connection connect gearbox.shaftOut to chuck.shaftIn;
    }

    abstract part def DrillingHeavyDuty :> Drilling {
        doc /* Drilling with the all-metal gearbox (takes the hammer clutch's shocks). */
        @SysmlStdProductLine::PlElement { role = "feature_variant"; variantOf = "Drilling"; }
        part : PlanetaryGearboxMetal :>> gearbox;
    }

    abstract part def Hammer :> CordlessPlatform {
        doc /* Hammer drilling into masonry: needs a drilling drive train. */
        @SysmlStdProductLine::PlElement { role = "feature"; requires = "Drilling"; }
        part hammerClutch : HammerClutch;
    }

    abstract part def Impact :> CordlessPlatform {
        doc /* Impact driving: the anvil on the motor shaft. */
        @SysmlStdProductLine::PlElement { role = "feature"; excludes = "Cutting"; }
        part anvil : ImpactAnvil;
        connection connect motor.shaftOut to anvil.shaftIn;
    }

    abstract part def Cutting :> CordlessPlatform {
        doc /* Cutting: blade arbor and the blade-guard interlock reported to the controller. */
        @SysmlStdProductLine::PlElement { role = "feature"; }
        part arbor : BladeArbor;
        part guard : GuardInterlock;
        connection connect motor.shaftOut to arbor.shaftIn;
        connection connect guard.statusOut to controller.guardIn;
    }

    abstract part def WorkLight :> CordlessPlatform {
        doc /* A work light, fed from the pack. */
        @SysmlStdProductLine::PlElement { role = "feature"; }
        part workLight : LedWorkLight;
        connection connect battery.powerOut to workLight.powerIn;
    }
}

package PowerToolsProducts {
    doc /* The products: core + product features + the module variants they pick. */
    private import ScalarValues::*;
    private import SI::*;
    private import PowerToolsModules::*;
    private import PowerToolsCore::*;
    private import PowerToolsFeatures::*;

    part def FleetTrackingFirmware {
        doc /* Fleet-tracking firmware: a software capability only the impact driver ships with. */
        attribute reportPeriod : Real default 2.0 [s];
    }

    part def Drill :> CordlessPlatform, Drilling, WorkLight {
        doc /* Drill-driver. */
        @SysmlStdProductLine::PlElement { role = "product"; }
    }

    part def HammerDrill :> CordlessPlatform, DrillingHeavyDuty, Hammer, WorkLight {
        doc /* Hammer drill: heavy-duty drilling, the hammer clutch and the high-power motor. */
        @SysmlStdProductLine::PlElement { role = "product"; }
        part : BrushlessMotorHighPower :>> motor;
    }

    part def ImpactDriver :> CordlessPlatform, Impact, WorkLight {
        doc /* Impact driver, with fleet tracking. */
        @SysmlStdProductLine::PlElement { role = "product"; }
        part fleetFirmware : FleetTrackingFirmware;
    }

    part def CircularSaw :> CordlessPlatform, Cutting {
        doc /* Circular saw: the high-power motor on the 5 Ah pack. */
        @SysmlStdProductLine::PlElement { role = "product"; }
        part : BrushlessMotorHighPower :>> motor;
        part : BatteryPack5Ah :>> battery;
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

// A crate checks this model with the line sysml_checks!
