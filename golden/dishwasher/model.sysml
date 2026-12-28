library package SysmlStdFlows {
    doc /*
        sysml-std library package defining universal physical flows, ports, links, and physics calcs.
        Flow items and generic physical links declare units without numeric placeholder defaults so
        specializing models never inherit fictional numbers.
    */
    private import ScalarValues::*;

    abstract item def PhysicalFlow {
        doc /* Root abstract item for any conserved physical or informational transfer. */
    }

    abstract item def EnergyFlow :> PhysicalFlow {
        doc /* Abstract energy transfer carrying power in Watts (`W`). */
        attribute power : Real {
            @SysmlStdUnits::Unit { symbol = "W"; }
        }
    }

    item def ElectricalEnergy :> EnergyFlow {
        doc /* Electrical power transfer (`V`, `A`, `W`). */
        attribute voltage : Real {
            @SysmlStdUnits::Unit { symbol = "V"; }
        }
        attribute current : Real {
            @SysmlStdUnits::Unit { symbol = "A"; }
        }
    }

    item def MechanicalEnergy :> EnergyFlow {
        doc /* Mechanical power transfer (`N`, `m/s`, `W`). */
        attribute force : Real {
            @SysmlStdUnits::Unit { symbol = "N"; }
        }
        attribute velocity : Real {
            @SysmlStdUnits::Unit { symbol = "m/s"; }
        }
    }

    item def ThermalEnergy :> EnergyFlow {
        doc /* Conductive/convective thermal energy flow (`K`, `W`). */
        attribute temperature : Real {
            @SysmlStdUnits::Unit { symbol = "K"; }
        }
    }

    item def RadiativeEnergy :> EnergyFlow {
        doc /* Electromagnetic / radiative energy transfer (sunlight, RF microwave, infrared). */
        attribute frequency : Real {
            @SysmlStdUnits::Unit { symbol = "Hz"; }
        }
    }

    item def AcousticEmission :> EnergyFlow {
        doc /* Acoustic pressure wave / mechanical noise emission (`Pa`, `Hz`). */
        attribute soundPressure : Real {
            @SysmlStdUnits::Unit { symbol = "Pa"; }
        }
        attribute dominantFreq : Real {
            @SysmlStdUnits::Unit { symbol = "Hz"; }
        }
    }

    abstract item def MaterialFlow :> PhysicalFlow {
        doc /* Abstract material / mass transfer (`kg/s`). */
        attribute massRate : Real {
            @SysmlStdUnits::Unit { symbol = "kg/s"; }
        }
    }

    item def FluidFlow :> MaterialFlow {
        doc /* Liquid or gas fluid flow (`kg/s`, `Pa`, `K`). */
        attribute pressure : Real {
            @SysmlStdUnits::Unit { symbol = "Pa"; }
        }
        attribute temperature : Real {
            @SysmlStdUnits::Unit { symbol = "K"; }
        }
    }

    abstract item def InformationFlow :> PhysicalFlow {
        doc /* Abstract information / signal transfer. */
    }

    item def ControlCommand :> InformationFlow {
        doc /* Actuator / subsystem control command payload. */
    }

    item def TelemetrySignal :> InformationFlow {
        doc /* Sensor measurement or status telemetry payload. */
    }

    item def HumanInputSignal :> InformationFlow {
        doc /* Human operator input action (press, turn, squeeze, pull). */
    }

    item def HumanFeedbackSignal :> InformationFlow {
        doc /* Visual or tactile feedback presented to a human operator. */
    }

    port def ElectricalPowerPort {
        doc /* Directed electrical power source port (connect to `Conjugated<ElectricalPowerPort>`). */
        out item electrical : ElectricalEnergy;
    }

    port def MechanicalPowerPort {
        doc /* Directed mechanical power output port (connect to `Conjugated<MechanicalPowerPort>`). */
        out item mechanical : MechanicalEnergy;
    }

    port def ThermalPort {
        doc /* Directed thermal heat output port (connect to `Conjugated<ThermalPort>`). */
        out item thermal : ThermalEnergy;
    }

    port def RadiativePort {
        doc /* Directed electromagnetic / radiative flux output port. */
        out item radiation : RadiativeEnergy;
    }

    port def FluidPort {
        doc /* Directed fluid mass-flow outlet port. */
        out item fluid : FluidFlow;
    }

    port def AcousticPort {
        doc /* Directed acoustic noise emission port. */
        out item acoustic : AcousticEmission;
    }

    abstract port def InfoPort {
        doc /* Abstract directed information output port. */
        out item info : InformationFlow;
    }

    port def CommandPort :> InfoPort {
        doc /* Directed control command output port. */
        out item cmd : ControlCommand;
    }

    port def TelemetryPort :> InfoPort {
        doc /* Directed sensor/status telemetry output port. */
        out item telemetry : TelemetrySignal;
    }

    port def HmiInputPort :> InfoPort {
        doc /* Directed human operator input port (button, dial, trigger, lever). */
        out item input : HumanInputSignal;
    }

    port def HmiFeedbackPort :> InfoPort {
        doc /* Directed human operator visual/haptic feedback port. */
        out item feedback : HumanFeedbackSignal;
    }

    port def DataBusPort {
        doc /* Bidirectional symmetric digital data bus port (CAN, I2C, Ethernet). */
        inout item packet : InformationFlow;
    }

    interface def ElectricalLink {
        doc /* Electrical power distribution wire / busbar link. */
        attribute transmissionEfficiency : Real;
        end supply : ElectricalPowerPort;
        end load : ~ElectricalPowerPort;
    }

    interface def MechanicalLink {
        doc /* Mechanical drive coupling (shaft, chain, gear mesh, direct drive). */
        attribute transmissionEfficiency : Real;
        end driver : MechanicalPowerPort;
        end driven : ~MechanicalPowerPort;
    }

    interface def ThermalLink {
        doc /* Thermal conduction or convection path. */
        end source : ThermalPort;
        end sink : ~ThermalPort;
    }

    interface def RadiativeLink {
        doc /* Radiative / electromagnetic energy transfer path (solar, RF waveguide, IR). */
        end emitter : RadiativePort;
        end receiver : ~RadiativePort;
    }

    interface def FluidLink {
        doc /* Fluid conduit (hose, pipe, atmospheric moisture transport, waterway). */
        end outlet : FluidPort;
        end inlet : ~FluidPort;
    }

    interface def AcousticLink {
        doc /* Acoustic noise propagation path into ambient space. */
        end emitter : AcousticPort;
        end sink : ~AcousticPort;
    }

    calc def usefulPowerWatts {
        doc /* Useful output power given input power and conversion efficiency (0..1). */
        in inputPowerW : Real;
        in efficiency : Real;
        return result : Real = inputPowerW * efficiency;
    }

    calc def wasteHeatWatts {
        doc /* Waste heat dissipated given input power and efficiency: `P_loss = P_in * (1 - eta)`. */
        in inputPowerW : Real;
        in efficiency : Real;
        return result : Real = inputPowerW * (1.0 - efficiency);
    }

    calc def electricalPowerWatts {
        doc /* Electrical power law: `P = V * I`. */
        in voltageV : Real;
        in currentA : Real;
        return result : Real = voltageV * currentA;
    }

    calc def mechanicalPowerWatts {
        doc /* Linear mechanical power law: `P = F * v`. */
        in forceN : Real;
        in velocityMS : Real;
        return result : Real = forceN * velocityMS;
    }

    calc def thermalRiseK {
        doc /* Steady-state temperature rise across thermal resistance: `dT = Q * R_th`. */
        in heatWatts : Real;
        in thermalResistanceKPerW : Real;
        return result : Real = heatWatts * thermalResistanceKPerW;
    }

    calc def massBalanceRate {
        doc /* Net reservoir mass balance rate: `dm/dt = inflow - outflow`. */
        in inflowKgS : Real;
        in outflowKgS : Real;
        return result : Real = inflowKgS - outflowKgS;
    }

    calc def sensibleHeatEnergyJ {
        doc /* Sensible heating energy: `E = m * c_p * dT`. */
        in massKg : Real;
        in specificHeatJKgK : Real;
        in deltaTempK : Real;
        return result : Real = massKg * specificHeatJKgK * deltaTempK;
    }

    calc def latentHeatPowerW {
        doc /* Latent phase-change heat power: `Q_dot = m_dot * L`. */
        in massRateKgS : Real;
        in latentHeatJPerKg : Real;
        return result : Real = massRateKgS * latentHeatJPerKg;
    }

    calc def heatingTimeS {
        doc /* Time required to deliver thermal energy `E` at power `P` and coupling efficiency `eta`. */
        in energyJ : Real;
        in powerW : Real;
        in efficiency : Real;
        return result : Real = energyJ / (powerW * efficiency);
    }

    calc def forcedConvectionTempRiseK {
        doc /* Forced-air / fluid convective temperature rise: `dT = Q / (m_dot * c_p)`. */
        in heatWatts : Real;
        in massFlowKgS : Real;
        in specificHeatJKgK : Real;
        return result : Real = heatWatts / (massFlowKgS * specificHeatJKgK);
    }

    calc def convectiveHeatLossW {
        doc /* Enclosure heat loss across thermal conductance `G` (`W/K`): `Q_loss = G * (T_in - T_amb)`. */
        in conductanceWPerK : Real;
        in tInternalK : Real;
        in tAmbientK : Real;
        return result : Real = conductanceWPerK * (tInternalK - tAmbientK);
    }

    calc def cascadedWasteHeatW {
        doc /* Total waste heat across a 3-stage cascaded powertrain (e.g. inverter -> motor -> gearbox). */
        in inputPowerW : Real;
        in effStage1 : Real;
        in effStage2 : Real;
        in effStage3 : Real;
        return result : Real = inputPowerW * (1.0 - effStage1 * effStage2 * effStage3);
    }

    calc def batteryRuntimeS {
        doc /* Battery runtime at constant load power: `t = E / P`. */
        in energyJ : Real;
        in loadPowerW : Real;
        return result : Real = energyJ / loadPowerW;
    }

    calc def reservoirResidenceTimeS {
        doc /* Mean reservoir residence time: `tau = M / outflow`. */
        in storedMassKg : Real;
        in outflowRateKgS : Real;
        return result : Real = storedMassKg / outflowRateKgS;
    }

    calc def inverseSquareFluxWM2 {
        doc /* Inverse-square radiative flux at distance `r`: `F = L / (4 * pi * r^2)`. */
        in luminosityW : Real;
        in distanceM : Real;
        return result : Real = luminosityW / (4.0 * 3.141592653589793 * distanceM * distanceM);
    }

    calc def radiativeInterceptPowerW {
        doc /* Radiative power absorbed by a spherical body of radius `R` and Bond albedo `a`. */
        in fluxWM2 : Real;
        in radiusM : Real;
        in bondAlbedo : Real;
        return result : Real = fluxWM2 * 3.141592653589793 * radiusM * radiusM * (1.0 - bondAlbedo);
    }

    calc def orbitalSpeedMS {
        doc /* Circular orbital speed: `v = 2 * pi * r / T`. */
        in orbitalRadiusM : Real;
        in orbitalPeriodS : Real;
        return result : Real = 2.0 * 3.141592653589793 * orbitalRadiusM / orbitalPeriodS;
    }

    calc def gravitationalForceN {
        doc /* Newtonian gravitational attraction force: `F = G * m1 * m2 / r^2`. */
        in m1Kg : Real;
        in m2Kg : Real;
        in distanceM : Real;
        return result : Real = 6.67430e-11 * m1Kg * m2Kg / (distanceM * distanceM);
    }

    calc def aeroDragPowerW {
        doc /* Aerodynamic drag power: `P_aero = 0.5 * rho * CdA * v^3`. */
        in airDensityKgM3 : Real;
        in cdaM2 : Real;
        in speedMS : Real;
        return result : Real = 0.5 * airDensityKgM3 * cdaM2 * speedMS * speedMS * speedMS;
    }

    calc def rollingResistancePowerW {
        doc /* Rolling resistance power: `P_roll = C_rr * m * g * v`. */
        in crr : Real;
        in totalMassKg : Real;
        in gravityMS2 : Real;
        in speedMS : Real;
        return result : Real = crr * totalMassKg * gravityMS2 * speedMS;
    }

    calc def brakingHeatPowerW {
        doc /* Instantaneous braking thermal dissipation power: `P_brake = m * a * v`. */
        in totalMassKg : Real;
        in decelMS2 : Real;
        in speedMS : Real;
        return result : Real = totalMassKg * decelMS2 * speedMS;
    }

    calc def attenuatedNoiseDb {
        doc /* Acoustic noise level after enclosure attenuation: `L_out = L_src - attenuation`. */
        in sourceDb : Real;
        in attenuationDb : Real;
        return result : Real = sourceDb - attenuationDb;
    }
}

library package SysmlStdComms {
    doc /*
        sysml-std library package. Abstract and generic channels declare units with no placeholder
        defaults; concrete protocol channels (UART, I2C, SPI, CAN-FD, Ethernet) carry normative
        nominal defaults. `rsysdsl lint` lists any inherited concrete defaults as `inherited_std_default`.
    */
    private import ScalarValues::*;
    private import SI::*;
    private import SysmlStdFlows::*;

    abstract interface def InfoChannel {
        doc /* Abstract root interface for all information transfer channels. */
        attribute symbolRate : Real {
            @SysmlStdUnits::Unit { symbol = "Hz"; }
        }
        attribute maxLatency : Real {
            @SysmlStdUnits::Unit { symbol = "s"; }
        }
        end tx : InfoPort;
        end rx : ~InfoPort;
    }

    interface def CommandChannel :> InfoChannel {
        doc /* Directed command channel carrying actuator commands. */
        end tx : CommandPort;
        end rx : ~CommandPort;
    }

    interface def TelemetryChannel :> InfoChannel {
        doc /* Directed telemetry channel carrying sensor readings or safety status. */
        end tx : TelemetryPort;
        end rx : ~TelemetryPort;
    }

    abstract interface def DigitalBusChannel {
        doc /* Abstract bidirectional digital bus (CAN-FD, I2C, SPI, UART, Ethernet). */
        attribute bitRate : Real {
            @SysmlStdUnits::Unit { symbol = "Hz"; }
        }
        attribute maxLatency : Real {
            @SysmlStdUnits::Unit { symbol = "s"; }
        }
        end endpointA : DataBusPort;
        end endpointB : DataBusPort;
    }

    interface def UartChannel :> DigitalBusChannel {
        doc /* Asynchronous serial UART link (e.g. 115.2 kbaud debug / BMS / HMI). */
        attribute :>> bitRate default 115200.0 [Hz];
        attribute :>> maxLatency default 0.01 [s];
    }

    interface def I2cChannel :> DigitalBusChannel {
        doc /* Two-wire I2C board-level bus (400 kHz Fast Mode sensors / EEPROM / BMS). */
        attribute :>> bitRate default 400000.0 [Hz];
        attribute :>> maxLatency default 0.005 [s];
    }

    interface def SpiChannel :> DigitalBusChannel {
        doc /* High-speed synchronous SPI bus (10 MHz ADC / display / motor driver). */
        attribute :>> bitRate default 10000000.0 [Hz];
        attribute :>> maxLatency default 0.0002 [s];
    }

    interface def CanFdChannel :> DigitalBusChannel {
        doc /* Deterministic multi-drop CAN-FD field bus (5 Mbps automotive/industrial). */
        attribute :>> bitRate default 5000000.0 [Hz];
        attribute :>> maxLatency default 0.002 [s];
    }

    interface def EthernetChannel :> DigitalBusChannel {
        doc /* High-throughput switched Ethernet packet channel (1 Gbps). */
        attribute :>> bitRate default 1000000000.0 [Hz];
        attribute :>> maxLatency default 0.0005 [s];
    }

    interface def HmiInputChannel :> InfoChannel {
        doc /* Human operator input interaction channel. */
        end operator : HmiInputPort;
        end panel : ~HmiInputPort;
    }

    interface def HmiFeedbackChannel :> InfoChannel {
        doc /* Visual / display feedback channel to a human operator. */
        end panel : HmiFeedbackPort;
        end operator : ~HmiFeedbackPort;
    }
}

library package SysmlStdPower {
    doc /*
        sysml-std library package. Abstract power bases declare units with no placeholder defaults;
        concrete standard supplies/stages carry generic library defaults that specializing models
        should redefine when their source specifies values (`rsysdsl lint` reports inherited ones
        as `inherited_std_default`).
    */
    private import ScalarValues::*;
    private import SI::*;
    private import SysmlStdFlows::*;

    abstract part def PowerElement {
        doc /* Abstract base for any electrical power-handling subsystem with thermal dissipation. */
        attribute mass : Real {
            @SysmlStdUnits::Unit { symbol = "kg"; }
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
        attribute ratedPower : Real {
            @SysmlStdUnits::Unit { symbol = "W"; }
            @SysmlStdBudget::BudgetRole { role = "power"; }
        }
        attribute efficiency : Real {
            @SysmlStdBudget::BudgetRole { role = "efficiency"; }
        }
        attribute wasteHeat : Real {
            @SysmlStdUnits::Unit { symbol = "W"; }
            @SysmlStdBudget::BudgetRole { role = "waste_heat"; }
        }
        port heatOut : ThermalPort;
    }

    abstract part def PowerSource :> PowerElement {
        doc /* Abstract electrical power source delivering regulated or mains voltage. */
        attribute nominalVoltage : Real {
            @SysmlStdUnits::Unit { symbol = "V"; }
        }
        attribute maxCurrent : Real {
            @SysmlStdUnits::Unit { symbol = "A"; }
        }
        port powerOut : ElectricalPowerPort;
    }

    part def AcMainsSupply :> PowerSource {
        doc /* Wall AC mains power supply input (120V/230V, 50/60 Hz). */
        attribute :>> nominalVoltage default 230.0 [V];
        attribute :>> maxCurrent default 16.0 [A];
        attribute mainsFrequency : Real default 50.0 [Hz];
    }

    abstract part def BatteryPack :> PowerSource {
        doc /*
            Abstract rechargeable battery pack with charge input, BMS bus/telemetry, and thermal limits.
            Inherits `nominal_voltage` and `max_current` from [`PowerSource`].
        */
        attribute energyCapacity : Real {
            @SysmlStdUnits::Unit { symbol = "J"; }
        }
        attribute stateOfCharge : Real;
        attribute maxCellTemp : Real {
            @SysmlStdUnits::Unit { symbol = "K"; }
        }
        port chargeIn : ~ElectricalPowerPort;
        port bmsTelemetry : TelemetryPort;
        port bmsBus : DataBusPort;
    }

    abstract part def PowerConverter :> PowerElement {
        doc /* Abstract electrical power converter (AC-DC PSU, DC-DC buck, HV transformer, inverter). */
        attribute outputVoltage : Real {
            @SysmlStdUnits::Unit { symbol = "V"; }
        }
        port powerIn : ~ElectricalPowerPort;
        port powerOut : ElectricalPowerPort;
    }

    part def AcDcPowerSupply :> PowerConverter {
        doc /* Switched-mode AC-DC power supply generating low-voltage DC logic rails. */
        attribute :>> outputVoltage default 12.0 [V];
    }

    part def BatteryCharger :> AcDcPowerSupply {
        doc /* Smart CC/CV battery charger with digital BMS handshake bus. */
        attribute maxChargeCurrent : Real default 4.0 [A];
        port bmsBus : DataBusPort;
    }

    part def HighVoltageTransformer :> PowerConverter {
        doc /* High-voltage step-up power transformer (e.g. microwave HV magnetron supply). */
        attribute :>> outputVoltage default 2100.0 [V];
        attribute humNoiseDb : Real default 48.0;
        port noiseOut : AcousticPort;
    }

    part def PowerSwitchStage :> PowerConverter {
        doc /* Electronically controlled power stage / MOSFET inverter / relay switch. */
        port cmdIn : ~CommandPort;
    }

    part def ThreePhaseInverter :> PowerSwitchStage {
        doc /* Three-phase PWM MOSFET inverter driving brushless motors with fault telemetry. */
        attribute pwmCarrierFreq : Real default 20000.0 [Hz];
        attribute overcurrentLimit : Real default 60.0 [A];
        port faultTelemetry : TelemetryPort;
    }

    abstract part def ElectricalLoad :> PowerElement {
        doc /* Abstract electrical load consuming electrical power and rejecting waste heat. */
        port powerIn : ~ElectricalPowerPort;
    }

    part def ResistiveHeater :> ElectricalLoad {
        doc /* Resistive electric heating element converting electrical power into intentional heat. */
        port heatDelivery : ThermalPort;
    }

    abstract part def RadiativeEmitterLoad :> ElectricalLoad {
        doc /* Electrical-to-electromagnetic emitter load (magnetron RF tube, IR/UV lamp, laser diode). */
        attribute emissionFrequency : Real {
            @SysmlStdUnits::Unit { symbol = "Hz"; }
        }
        attribute radiativeOutputPower : Real {
            @SysmlStdUnits::Unit { symbol = "W"; }
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
        port radiationOut : RadiativePort;
    }
}

library package SysmlStdMechanics {
    doc /*
        sysml-std library package. Abstract mechanical bases declare units with no placeholder
        defaults; concrete standard parts carry generic library defaults that specializing models
        should redefine when their source specifies values (`rsysdsl lint` reports inherited ones
        as `inherited_std_default`).
    */
    private import ScalarValues::*;
    private import SI::*;
    private import SysmlStdFlows::*;

    abstract part def PhysicalComponent {
        doc /* Abstract physical component with mass, thermal rejection, and acoustic emission. */
        attribute mass : Real {
            @SysmlStdUnits::Unit { symbol = "kg"; }
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
        attribute heatDissipation : Real {
            @SysmlStdUnits::Unit { symbol = "W"; }
            @SysmlStdBudget::BudgetRole { role = "waste_heat"; }
        }
        attribute noiseLevelDb : Real;
        port heatOut : ThermalPort;
        port noiseOut : AcousticPort;
    }

    abstract part def StructuralFrame :> PhysicalComponent {
        doc /* Abstract load-bearing structural frame / chassis / enclosure. */
        attribute maxLoad : Real {
            @SysmlStdUnits::Unit { symbol = "N"; }
        }
    }

    abstract part def ThermalEnclosure :> StructuralFrame {
        doc /* Abstract thermally & acoustically insulated enclosure/cavity/tub (dishwasher tub, oven cavity). */
        attribute thermalConductanceWPerK : Real {
            @SysmlStdUnits::Unit { symbol = "W/K"; }
        }
        attribute acousticAttenuationDb : Real;
        port heatIn : ~ThermalPort;
    }

    abstract part def RadiativeConduit :> PhysicalComponent {
        doc /* Abstract electromagnetic / radiative waveguide or optical conduit. */
        attribute transmissionEfficiency : Real;
        port radiationIn : ~RadiativePort;
        port radiationOut : RadiativePort;
    }

    abstract part def FrictionBrake :> PhysicalComponent {
        doc /* Abstract friction brake converting kinetic/mechanical energy into braking heat. */
        attribute maxBrakingForce : Real {
            @SysmlStdUnits::Unit { symbol = "N"; }
        }
        attribute thermalCapacityPower : Real {
            @SysmlStdUnits::Unit { symbol = "W"; }
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
        port actuationIn : ~HmiInputPort;
    }

    abstract part def RotatingWheel :> PhysicalComponent {
        doc /* Abstract rotating wheel/tire assembly with rolling resistance and road/hub acoustic emission. */
        attribute wheelRadius : Real {
            @SysmlStdUnits::Unit { symbol = "m"; }
        }
        attribute rollingResistanceCoeff : Real;
        port driveIn : ~MechanicalPowerPort;
    }

    abstract part def FluidDistributor :> PhysicalComponent {
        doc /* Abstract hydraulic spray arm / nozzle / fluid manifold distributor. */
        port fluidIn : ~FluidPort;
        port fluidOut : FluidPort;
    }

    abstract part def ElectricMotor :> PhysicalComponent {
        doc /* Abstract electric rotary motor converting electrical power to mechanical shaft power. */
        attribute ratedPower : Real {
            @SysmlStdUnits::Unit { symbol = "W"; }
            @SysmlStdBudget::BudgetRole { role = "power"; }
        }
        attribute efficiency : Real {
            @SysmlStdBudget::BudgetRole { role = "efficiency"; }
        }
        attribute ratedRotationFreq : Real {
            @SysmlStdUnits::Unit { symbol = "Hz"; }
        }
        port powerIn : ~ElectricalPowerPort;
        port cmdIn : ~CommandPort;
        port mechOut : MechanicalPowerPort;
    }

    part def BrushlessDcMotor :> ElectricMotor {
        doc /* High-efficiency brushless DC motor (cordless power tools, variable-speed pumps). */
        attribute :>> efficiency default 0.88;
    }

    abstract part def MechanicalTransmission :> PhysicalComponent {
        doc /* Abstract mechanical transmission (gearbox, chain drive, belt, reducer). */
        attribute gearRatio : Real;
        attribute efficiency : Real {
            @SysmlStdBudget::BudgetRole { role = "efficiency"; }
        }
        port mechIn : ~MechanicalPowerPort;
        port mechOut : MechanicalPowerPort;
    }

    abstract part def FluidPump :> PhysicalComponent {
        doc /* Abstract electrically driven fluid pump (circulation, drain, coolant). */
        attribute flowRate : Real {
            @SysmlStdUnits::Unit { symbol = "kg/s"; }
        }
        attribute ratedPower : Real {
            @SysmlStdUnits::Unit { symbol = "W"; }
            @SysmlStdBudget::BudgetRole { role = "power"; }
        }
        port powerIn : ~ElectricalPowerPort;
        port cmdIn : ~CommandPort;
        port fluidIn : ~FluidPort;
        port fluidOut : FluidPort;
    }

    part def FluidValve :> PhysicalComponent {
        doc /* Electrically actuated fluid solenoid valve. */
        attribute maxFlowRate : Real default 0.10 [kg/s];
        port cmdIn : ~CommandPort;
        port fluidIn : ~FluidPort;
        port fluidOut : FluidPort;
    }

    part def CoolingFan :> PhysicalComponent {
        doc /* Forced-air cooling fan removing waste heat and emitting fan noise. */
        attribute airflowRate : Real default 0.03 [kg/s];
        attribute ratedPower : Real default 15.0 [W] {
            @SysmlStdBudget::BudgetRole { role = "power"; }
        }
        port powerIn : ~ElectricalPowerPort;
        port heatIn : ~ThermalPort;
    }

    part def SafetyInterlockSwitch :> PhysicalComponent {
        doc /* Mechanical safety interlock switch (e.g. appliance door latch, saw guard, trigger lock). */
        attribute cutoffLatency : Real default 0.015 [s] {
            @SysmlStdBudget::BudgetRole { role = "latency"; }
        }
        port mechanicalActuation : ~HmiInputPort;
        port interlockStatus : TelemetryPort;
    }

    part def AmbientEnvironment {
        doc /* Ambient room / outdoor thermal and acoustic sink for physical boundary closure. */
        attribute ambientTemperature : Real default 295.15 [K];
        attribute ambientPressure : Real default 101325.0 [Pa];
        port heatSink : ~ThermalPort;
        port noiseSink : ~AcousticPort;
    }
}

library package SysmlStdElectronics {
    doc /*
        sysml-std library package. Abstract electronics bases declare units with no placeholder
        defaults; concrete sensor types carry generic library defaults that specializing models
        should redefine when their source specifies values (`rsysdsl lint` reports inherited ones
        as `inherited_std_default`).
    */
    private import ScalarValues::*;
    private import SI::*;
    private import SysmlStdFlows::*;

    abstract part def ElectronicUnit {
        doc /* Abstract electronic PCB/IC unit with DC power input and waste heat dissipation. */
        attribute mass : Real {
            @SysmlStdUnits::Unit { symbol = "kg"; }
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
        attribute supplyVoltage : Real {
            @SysmlStdUnits::Unit { symbol = "V"; }
        }
        attribute powerDraw : Real {
            @SysmlStdUnits::Unit { symbol = "W"; }
            @SysmlStdBudget::BudgetRole { role = "power"; }
        }
        port powerIn : ~ElectricalPowerPort;
        port heatOut : ThermalPort;
    }

    abstract part def Microcontroller :> ElectronicUnit {
        doc /* Abstract embedded microcontroller executing control logic and state machines. */
        attribute clockFreq : Real {
            @SysmlStdUnits::Unit { symbol = "Hz"; }
        }
        port sensorIn : ~TelemetryPort;
        port cmdOut : CommandPort;
        port bus : DataBusPort;
    }

    abstract part def SensorBase :> ElectronicUnit {
        doc /* Abstract physical-to-digital transducer / sensor. */
        attribute sampleRate : Real {
            @SysmlStdUnits::Unit { symbol = "Hz"; }
        }
        port readingOut : TelemetryPort;
    }

    part def TemperatureSensor :> SensorBase {
        doc /* Temperature sensor (NTC thermistor / RTD / thermocouple). */
        attribute maxMeasurableTemp : Real default 373.15 [K];
        port thermalSense : ~ThermalPort;
    }

    part def FluidSensor :> SensorBase {
        doc /* Fluid property sensor (water level, turbidity, flow rate, or pressure). */
        port fluidSense : ~FluidPort;
    }
}

library package SysmlStdHmi {
    doc /*
        sysml-std library package. Abstract HMI bases declare units with no placeholder defaults;
        concrete `HumanOperator` carries reference human defaults (`rsysdsl lint` reports inherited
        ones as `inherited_std_default`).
    */
    private import ScalarValues::*;
    private import SI::*;
    private import SysmlStdFlows::*;
    private import SysmlStdMechanics::*;

    part def HumanOperator {
        doc /* Human operator / rider / appliance user interacting via controls, displays, and mechanical effort. */
        attribute mass : Real default 75.0 [kg] {
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
        attribute sustainedMechPower : Real default 200.0 [W] {
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
        port userInput : HmiInputPort;
        port userFeedback : ~HmiFeedbackPort;
        port mechEffort : MechanicalPowerPort;
    }

    abstract part def MechanicalHmiControl :> PhysicalComponent {
        doc /* Abstract zero-electricity mechanical HMI control (handlebars, brake levers, pedals, knobs). */
        port userIn : ~HmiInputPort;
    }

    abstract part def HmiPanel {
        doc /* Abstract powered HMI control panel bridging human interaction with embedded electronics. */
        attribute mass : Real {
            @SysmlStdUnits::Unit { symbol = "kg"; }
            @SysmlStdBudget::BudgetRole { role = "mass"; }
        }
        attribute powerDraw : Real {
            @SysmlStdUnits::Unit { symbol = "W"; }
            @SysmlStdBudget::BudgetRole { role = "power"; }
        }
        attribute chimeLevelDb : Real;
        port powerIn : ~ElectricalPowerPort;
        port userIn : ~HmiInputPort;
        port userOut : HmiFeedbackPort;
        port cmdToLogic : CommandPort;
        port statusFromLogic : ~TelemetryPort;
        port chimeOut : AcousticPort;
        port heatOut : ThermalPort;
    }
}

library package SysmlStdNatural {
    doc /*
        sysml-std library package. Abstract natural bases declare units with no placeholder defaults;
        concrete physical reference bodies (`StarBody`, `DeepSpaceSink`, `ThermodynamicParcel`) carry
        physical reference defaults (`rsysdsl lint` reports inherited ones as `inherited_std_default`).
    */
    private import ScalarValues::*;
    private import SI::*;
    private import SysmlStdFlows::*;

    abstract part def NaturalBody {
        doc /* Abstract macroscopic natural body with mass, radius, and surface temperature. */
        attribute mass : Real {
            @SysmlStdUnits::Unit { symbol = "kg"; }
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
        attribute radius : Real {
            @SysmlStdUnits::Unit { symbol = "m"; }
        }
        attribute surfaceTemperature : Real {
            @SysmlStdUnits::Unit { symbol = "K"; }
        }
    }

    part def StarBody :> NaturalBody {
        doc /* Radiating star emitting electromagnetic luminosity (`W`). */
        attribute luminosity : Real default 3.828e26 [W] {
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
        port radiationOut : RadiativePort;
    }

    abstract part def PlanetaryBody :> NaturalBody {
        doc /* Abstract orbiting celestial body receiving stellar radiation and re-radiating thermal energy. */
        attribute orbitalRadius : Real {
            @SysmlStdUnits::Unit { symbol = "m"; }
        }
        attribute orbitalPeriod : Real {
            @SysmlStdUnits::Unit { symbol = "s"; }
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
        attribute bondAlbedo : Real;
        port radiationIn : ~RadiativePort;
        port thermalEmission : ThermalPort;
    }

    part def RockyPlanet :> PlanetaryBody {
        doc /* Terrestrial rocky planet (Mercury, Venus, Earth, Mars). */
    }

    part def GasGiant :> PlanetaryBody {
        doc /* Hydrogen/helium gas giant (Jupiter, Saturn). */
    }

    part def IceGiant :> PlanetaryBody {
        doc /* Volatile-rich ice giant (Uranus, Neptune). */
    }

    part def NaturalSatellite :> PlanetaryBody {
        doc /* Natural satellite orbiting a host planet. */
    }

    abstract part def FluidReservoir {
        doc /* Abstract physical fluid reservoir conserving water/fluid mass and thermal energy. */
        attribute storedMass : Real {
            @SysmlStdUnits::Unit { symbol = "kg"; }
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
        attribute temperature : Real {
            @SysmlStdUnits::Unit { symbol = "K"; }
        }
        port inflow : ~FluidPort;
        port outflow : FluidPort;
        port heatIn : ~ThermalPort;
        port heatOut : ThermalPort;
    }

    abstract part def HydrologicReservoir :> FluidReservoir {
        doc /* Abstract hydrologic reservoir adding evaporation, precipitation, runoff, and latent heat fluxes. */
        attribute evaporationRate : Real {
            @SysmlStdUnits::Unit { symbol = "kg/s"; }
        }
        attribute precipitationRate : Real {
            @SysmlStdUnits::Unit { symbol = "kg/s"; }
        }
        attribute runoffRate : Real {
            @SysmlStdUnits::Unit { symbol = "kg/s"; }
        }
        attribute latentHeatFlux : Real {
            @SysmlStdUnits::Unit { symbol = "W"; }
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
    }

    part def DeepSpaceSink {
        doc /* Deep space cosmic-microwave-background thermal/radiative sink (`2.725 K`). */
        attribute cmbTemperature : Real default 2.725 [K];
        port thermalSink : ~ThermalPort;
        port radiationSink : ~RadiativePort;
    }

    part def ThermodynamicParcel {
        doc /* Thermodynamic state parcel for phase-change state machines (solid/liquid/vapor). */
        attribute temperatureK : Real default 293.15 [K];
        attribute pressurePa : Real default 101325.0 [Pa];
    }
}

library package SysmlStdSoftware {
    doc /*
        sysml-std library package for SW/HW execution architecture. Every base is abstract and
        declares units with no placeholder defaults.
    */
    private import ScalarValues::*;
    private import SI::*;
    private import SysmlStdFlows::*;
    private import SysmlStdComms::*;

    abstract item def SwData :> InformationFlow {
        doc /* Abstract software data payload exchanged between partitions (a message, a signal set). */
    }

    abstract port def SwDataPort :> InfoPort {
        doc /*
            Abstract directed software data output port. Specialize it per payload (with an
            `#[sysml::out_item]` of a `SwData` specialization); the receiving side is
            `Conjugated<...>`.
        */
        out item data : SwData;
    }

    abstract interface def SwDataLink :> InfoChannel {
        doc /*
            Abstract software data link between two partitions. Specialize it per payload port so
            `#[sysml::connect(interface = ...)]` checks both ends at compile time.
        */
        end tx : SwDataPort;
        end rx : ~SwDataPort;
    }

    abstract part def SwTask {
        doc /*
            Abstract periodic task / thread executing inside a [`SwPartition`]. Timing is checked
            by lint `E003` (`wcet <= deadline <= period`, node utilization), not by `budget`.
        */
        attribute period : Real {
            doc /* Activation period. */
            @SysmlStdUnits::Unit { symbol = "s"; }
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
        attribute deadline : Real {
            doc /* Relative deadline. */
            @SysmlStdUnits::Unit { symbol = "s"; }
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
        attribute wcet : Real {
            doc /* Worst-case execution time. */
            @SysmlStdUnits::Unit { symbol = "s"; }
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
    }

    abstract part def SwPartition {
        doc /*
            Abstract software partition / process: owns tasks (part usages typed by `SwTask`
            specializations) and `SwDataPort` ports; its ASIL comes from the safety goals it
            satisfies.
        */
    }

    abstract part def AiComponent :> SwPartition {
        doc /*
            Marker: a partition whose behavior is produced by a machine-learned / AI component
            (ISO/PAS 8800). Lint `E004` flags it feeding an ASIL C/D partition without a guardrail.
        */
    }

    abstract part def SafetyGuardrail :> SwPartition {
        doc /*
            Marker: an explicit safety monitor / guardrail partition (plausibility checker, RSS
            monitor) that may mediate QM or AI data into ASIL C/D consumers.
        */
    }

    abstract part def ComputeNode {
        doc /*
            Abstract compute node (ECU / SoC / MCU core cluster) that partitions and tasks are
            allocated to. Utilization limit = `maxUtilization * cores` (lint `E003`).
        */
        attribute cores : Integer {
            doc /* Number of cores tasks may be scheduled on. */
        }
        attribute maxUtilization : Real {
            doc /* Schedulable utilization limit per core (0..1). */
        }
    }

    abstract part def BusChannel {
        doc /* Abstract bus / channel (CAN-FD, Automotive Ethernet, UART) carrying software data. */
        attribute latency : Real {
            doc /* Worst-case transfer latency (a `latency` budget contributor). */
            @SysmlStdUnits::Unit { symbol = "s"; }
            @SysmlStdBudget::BudgetRole { role = "latency"; }
        }
    }
}

library package SysmlStdTiming {
    doc /* sysml-std library package for IEEE 802.1AS (gPTP) & switched Ethernet timing architectures. */
    private import ScalarValues::*;
    private import SI::*;
    private import SysmlStdFlows::*;
    private import SysmlStdComms::*;

    item def PtpSyncFrame :> InformationFlow {
        doc /* IEEE 802.1AS / 1588 timing frame carrying origin timestamp and accumulated residence correction. */
        attribute originTimestamp : Real {
            @SysmlStdUnits::Unit { symbol = "s"; }
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
        attribute correctionField : Real {
            @SysmlStdUnits::Unit { symbol = "s"; }
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
    }

    item def SwitchedFrame :> InformationFlow {
        doc /* Switched Ethernet data-plane frame carrying length and QoS priority class. */
        attribute frameBytes : Real;
        attribute priorityClass : Real;
    }

    port def PtpMasterPort :> InfoPort {
        doc /*
            Directed gPTP timing output port (master side). Connects to `Conjugated<PtpMasterPort>`
            on the slave side so clock-tree direction is enforced at `rustc` compile time.
        */
        out item syncFrame : PtpSyncFrame;
    }

    port def SwitchedEthernetPort :> DataBusPort {
        doc /* Symmetric switched Ethernet port carrying bidirectional L2 frames. */
        inout item 'frame' : SwitchedFrame;
    }

    abstract interface def PtpSyncLink :> InfoChannel {
        doc /* Abstract directed gPTP timing channel from a master port to a slave port. */
        attribute propagationDelay : Real {
            @SysmlStdUnits::Unit { symbol = "s"; }
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
        attribute delayAsymmetry : Real {
            @SysmlStdUnits::Unit { symbol = "s"; }
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
        end master : PtpMasterPort;
        end slave : ~PtpMasterPort;
    }

    abstract interface def SwitchedEthernetLink :> DigitalBusChannel {
        doc /* Abstract switched Ethernet link carrying propagation delay and egress queue capacity. */
        attribute propagationDelay : Real {
            @SysmlStdUnits::Unit { symbol = "s"; }
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
        attribute queueCapacity : Real;
        end portA : SwitchedEthernetPort;
        end portB : SwitchedEthernetPort;
    }

    abstract part def PtpClockNode {
        doc /* Abstract node with a local oscillator participating in gPTP synchronization. */
        attribute oscillatorDriftPpm : Real {
            doc /* Natural free-running oscillator frequency offset in parts per million (`ppm`). */
        }
        attribute syncInterval : Real {
            doc /* gPTP Sync message transmission interval. */
            @SysmlStdUnits::Unit { symbol = "s"; }
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
        attribute pdelayInterval : Real {
            doc /* Peer-delay (Pdelay_Req) measurement interval. */
            @SysmlStdUnits::Unit { symbol = "s"; }
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
    }

    abstract part def PtpGrandmaster :> PtpClockNode {
        doc /* Abstract IEEE 802.1AS Grandmaster clock sourcing authoritative time. */
        port ptpOut : PtpMasterPort;
    }

    abstract part def TimeAwareBridge :> PtpClockNode {
        doc /* Abstract IEEE 802.1AS Time-Aware Bridge (switch) with egress QoS priority queues. */
        attribute queueCapacity : Real {
            doc /* Per-queue packet capacity on congested egress ports. */
        }
        attribute untaggedPriorityClass : Real {
            doc /*
                Egress priority bucket assigned to untagged frames (including `0x88F7` gPTP):
                `0` = high priority, `1` = best effort.
            */
        }
        attribute residenceTimeBudget : Real {
            doc /* Target upper bound on bridge residence time. */
            @SysmlStdUnits::Unit { symbol = "s"; }
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
        port ptpIn : ~PtpMasterPort;
        port ptpOut : PtpMasterPort;
    }

    abstract part def PtpEndStation :> PtpClockNode {
        doc /* Abstract IEEE 802.1AS End Station (ordinary clock / slave client). */
        port ptpIn : ~PtpMasterPort;
    }

    calc def serializationDelayS {
        doc /* Wire serialization delay [s] for a frame of `frame_bytes` at `bit_rate_hz` [bit/s]. */
        in frameBytes : Real;
        in bitRateHz : Real;
        return result : Real = (frameBytes * 8.0) / bitRateHz;
    }

    calc def driftOffsetS {
        doc /* Uncorrected clock drift [s] over interval `dt_s` [s] for an oscillator offset of `drift_ppm`. */
        in dtS : Real;
        in driftPpm : Real;
        return result : Real = dtS * driftPpm * 1e-6;
    }
}

package DishwasherModel {
    private import ScalarValues::*;
    private import SI::*;
    private import SysmlStdFlows::*;
    private import SysmlStdComms::*;
    private import SysmlStdPower::*;
    private import SysmlStdMechanics::*;
    private import SysmlStdElectronics::*;
    private import SysmlStdHmi::*;

    item def CycleStartTrigger {
        doc /* Cycle start/selection command issued by HMI to controller. */
        attribute targetTempK : Real default 333.15 [K];
        attribute startPressedFlag : Real default 1.0;
    }

    item def WaterLevelTrigger {
        doc /* Water fill level event reported by the turbidity/level sensor. */
        attribute fillCompleteFlag : Real default 1.0;
        attribute floodDetectedFlag : Real default 0.0;
    }

    item def StageProgressTrigger {
        doc /* Rinse/dry/drain stage completion event. */
        attribute stageCompleteFlag : Real default 0.0;
        attribute floodDetectedFlag : Real default 0.0;
    }

    item def DoorLatchTrigger {
        doc /* Door latch state change event from safety interlock switch. */
        attribute doorClosedFlag : Real default 1.0;
    }

    calc def totalCycleEnergyJ {
        doc /* Total electrical energy consumed over a complete wash cycle in Joules. */
        in heatingJ : Real;
        in pumpPowerW : Real;
        in pumpDurationS : Real;
        in electronicsPowerW : Real;
        in cycleDurationS : Real;
        attribute pumpJ = pumpPowerW * pumpDurationS;
        attribute electronicsJ = electronicsPowerW * cycleDurationS;
        return result : Real = heatingJ + pumpJ + electronicsJ;
    }

    requirement def <'DW-001'> HygienicWashTemperatureReq {
        doc /* DW-001: The wash heating subsystem shall reach at least 333.15 K (60 C) for hygienic sanitation. */
        attribute minWashTempK : Real default 333.15 [K];
        attribute achievedWashTempK : Real default 338.15 [K];
        require constraint { achievedWashTempK >= minWashTempK }
    }

    requirement def <'DW-002'> QuietOperationNoiseReq {
        doc /* DW-002: The enclosed dishwasher shall emit <= 46.0 dB acoustic noise into the ambient room. */
        attribute maxNoiseDb : Real default 46.0;
        attribute emittedNoiseDb : Real default 44.0;
        require constraint { emittedNoiseDb <= maxNoiseDb }
    }

    requirement def <'DW-003'> PeakMainsPowerBudgetReq {
        doc /* DW-003: Total simultaneous dishwasher electrical draw shall not exceed 2200 W mains limit. */
        attribute maxMainsPowerW : Real default 2200.0 [W];
        attribute peakPowerW : Real default 1920.0 [W];
        require constraint { peakPowerW <= maxMainsPowerW }
    }

    requirement def <'DW-004'> DoorOpenSafetyInterlockReq {
        doc /* DW-004: Opening the door shall interlock heater and pump power within 0.050 s. */
        attribute maxInterlockLatencyS : Real default 0.050 [s];
        attribute cutoffLatencyS : Real default 0.015 [s];
        require constraint { cutoffLatencyS <= maxInterlockLatencyS }
    }

    action def RegulatePowerAndHeating;

    action def CirculateAndDrainWashWater;

    action def ExecuteWashCycleLogic;

    action def PresentCycleStatusAndChime;

    part def DishwasherAcMains :> AcMainsSupply {
        doc /* 230 V / 50 Hz AC mains input feed specializing `AcMainsSupply`. */
        attribute :>> nominalVoltage default 230.0 [V];
        attribute :>> maxCurrent default 16.0 [A];
        port :>> powerOut;
    }

    part def LogicDcPsu :> AcDcPowerSupply {
        doc /* 12 V / 5 V DC logic rail power supply specializing `AcDcPowerSupply`. */
        attribute :>> ratedPower default 20.0 [W];
        attribute :>> outputVoltage default 12.0 [V];
        attribute :>> efficiency default 0.88;
        attribute mcuRailVoltage : Real default 5.0 [V];
        port :>> powerIn;
        port :>> powerOut;
        port :>> heatOut;
    }

    part def TriacRelayStage :> PowerSwitchStage {
        doc /* Triac / relay power switching stage for the wash heater and pumps. */
        attribute :>> ratedPower default 2100.0 [W];
        attribute :>> outputVoltage default 230.0 [V];
        port :>> powerIn;
        port :>> powerOut;
        port :>> cmdIn;
    }

    part def WashHeater :> ResistiveHeater {
        doc /* 1800 W tubular resistive sump heater converting electrical energy to wash water heat. */
        attribute :>> ratedPower default 1800.0 [W];
        attribute :>> efficiency default 0.96;
        attribute maxOperatingTemp : Real default 338.15 [K];
        port :>> powerIn;
        port :>> heatDelivery;
        satisfy requirement : HygienicWashTemperatureReq;
    }

    part def PowerSubsystem {
        doc /* Power conversion & switching domain: mains feed, 12V/5V DC PSU, triac/relay driver, 1800 W heater. */
        attribute peakPowerDraw : Real default 1920.0 [W] {
            doc /* Aggregate of the subsystem's loads: counted through its parts, not again here. */
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
        attribute logicRailVoltage : Real default 12.0 [V];
        attribute mcuRailVoltage : Real default 5.0 [V];
        part mainsSupply : DishwasherAcMains;
        part dcPsu : LogicDcPsu;
        part powerSwitch : TriacRelayStage;
        part washHeater : WashHeater;
        port dcRailOut : ElectricalPowerPort;
        port switchedPumpPowerOut : ElectricalPowerPort;
        port switchCmdIn : ~CommandPort;
        port heaterThermalOut : ThermalPort;
        port psuWasteHeatOut : ThermalPort;
        perform action regulate : RegulatePowerAndHeating;
        interface mainsToDcPsu : ElectricalLink connect mainsSupply.powerOut to dcPsu.powerIn;
        interface mainsToSwitchStage : ElectricalLink connect mainsSupply.powerOut to powerSwitch.powerIn;
        interface switchToHeater : ElectricalLink connect powerSwitch.powerOut to washHeater.powerIn;
        satisfy requirement : PeakMainsPowerBudgetReq;
    }

    part def InletSolenoidValve :> FluidValve {
        doc /* Cold-water inlet solenoid valve. */
        attribute :>> maxFlowRate default 0.12 [kg/s];
        port :>> cmdIn;
        port :>> fluidIn;
        port :>> fluidOut;
    }

    part def CirculationPump :> FluidPump {
        doc /* High-flow wash circulation pump feeding spray arms. */
        attribute :>> flowRate default 0.75 [kg/s];
        attribute :>> ratedPower default 95.0 [W];
        attribute :>> noiseLevelDb default 43.0;
        port :>> powerIn;
        port :>> cmdIn;
        port :>> fluidIn;
        port :>> fluidOut;
        port :>> noiseOut;
    }

    part def DrainPump :> FluidPump {
        doc /* Waste-water drain pump discharging sump water. */
        attribute :>> flowRate default 0.35 [kg/s];
        attribute :>> ratedPower default 35.0 [W];
        attribute :>> noiseLevelDb default 45.0;
        port :>> powerIn;
        port :>> cmdIn;
        port :>> fluidIn;
        port :>> fluidOut;
        port :>> noiseOut;
    }

    part def SprayArmAssembly :> FluidDistributor {
        doc /* Rotary hydraulic spray arm assembly dispersing pressurized wash water. */
        attribute :>> noiseLevelDb default 42.0;
        port :>> fluidIn;
        port :>> fluidOut;
    }

    part def WashTub :> ThermalEnclosure {
        doc /* Insulated stainless-steel wash tub with water volume, thermal retention, and acoustic insulation. */
        attribute :>> noiseLevelDb default 44.0;
        attribute :>> thermalConductanceWPerK default 1.8 [W/K];
        attribute :>> acousticAttenuationDb default 14.0;
        attribute waterVolume : Real default 4.5 [L];
        attribute waterMass : Real default 4.5 [kg] {
            doc /* Water charge (a consumable load), not equipment mass. */
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
        port :>> heatIn;
        port :>> heatOut;
        port :>> noiseOut;
        port fluidIn : ~FluidPort;
        port fluidOut : FluidPort;
        satisfy requirement : QuietOperationNoiseReq;
    }

    part def FluidicMechSubsystem {
        doc /* Fluidic & mechanical domain: inlet valve, circulation/drain pumps, spray arms, insulated tub. */
        part inletValve : InletSolenoidValve;
        part circPump : CirculationPump;
        part drainPump : DrainPump;
        part sprayArm : SprayArmAssembly;
        part washTub : WashTub;
        port pumpPowerIn : ~ElectricalPowerPort;
        port fluidicCmdIn : ~CommandPort;
        port tubHeatIn : ~ThermalPort;
        port tubHeatToSensor : ThermalPort;
        port tubHeatToAmbient : ThermalPort;
        port tubFluidToSensor : FluidPort;
        port ambientNoiseOut : AcousticPort;
        perform action circulateAndDrain : CirculateAndDrainWashWater;
        interface inletToTub : FluidLink connect inletValve.fluidOut to washTub.fluidIn;
        interface tubToCircPump : FluidLink connect washTub.fluidOut to circPump.fluidIn;
        interface circPumpToSprayArm : FluidLink connect circPump.fluidOut to sprayArm.fluidIn;
        interface sprayArmToTub : FluidLink connect sprayArm.fluidOut to washTub.fluidIn;
        interface tubToDrainPump : FluidLink connect washTub.fluidOut to drainPump.fluidIn;
    }

    part def WashControllerMcu :> Microcontroller {
        doc /* Embedded wash cycle microcontroller orchestrating heating, pumps, sensors, and safety. */
        attribute :>> powerDraw default 2.5 [W];
        attribute targetWashTempK : Real default 333.15 [K];
        attribute doorClosedFactor : Real default 0.5;
        attribute floodTripFactor : Real default 0.5;
        attribute thermostatTempK : Real default 338.15 [K] {
            doc /* Heating stops above this temperature and goes on below it. */
        }
        attribute washTime : ISQ::DurationValue default 900.0 [s] {
            doc /* Shortest time of the wash stage. */
        }
        attribute stageTime : ISQ::DurationValue default 300.0 [s] {
            doc /* Time of the rinse and of the dry stage. */
        }
        attribute waterTempK : Real default 288.15 [K] {
            doc /* Reading of the sump temperature sensor. */
        }
        attribute waterMassKg : Real default 0.0 [kg] {
            doc /* Reading of the level sensor. */
        }
        attribute heaterOn : Boolean default false {
            doc /* Command to the wash heater. */
        }
        attribute circPumpOn : Boolean default false {
            doc /* Command to the circulation pump. */
        }
        attribute drainPumpOn : Boolean default false {
            doc /* Command to the drain pump. */
        }
        port :>> powerIn;
        port :>> cmdOut;
        port :>> sensorIn;
        port mcuHmiCmdIn : ~CommandPort;
        port mcuHmiStatusOut : TelemetryPort;
        port levelTelemetryIn : ~TelemetryPort;
        port interlockTelemetryIn : ~TelemetryPort;
    }

    part def WaterTempSensor :> TemperatureSensor {
        doc /* Sump NTC temperature sensor. */
        attribute :>> maxMeasurableTemp default 368.15 [K];
        port :>> powerIn;
        port :>> thermalSense;
        port :>> readingOut;
    }

    part def TurbidityLevelSensor :> FluidSensor {
        doc /* Optical turbidity and sump flood/water-level sensor. */
        attribute opticalGainFactor : Real default 1.0;
        port :>> powerIn;
        port :>> fluidSense;
        port :>> readingOut;
    }

    part def DoorLatchInterlock :> SafetyInterlockSwitch {
        doc /* Mechanical-electrical door latch safety interlock switch. */
        attribute :>> cutoffLatency default 0.015 [s];
        port :>> mechanicalActuation;
        port :>> interlockStatus;
        satisfy requirement : DoorOpenSafetyInterlockReq;
    }

    action def WashAndHeat {
        inout mcu : WashControllerMcu;
        doc /* Wash water circulates; the heater holds it at the thermostat's temperature. */
        assign mcu.heaterOn := mcu.waterTempK < mcu.thermostatTempK;
        then assign mcu.circPumpOn := true;
        then assign mcu.drainPumpOn := false;
    }

    action def Circulate {
        inout mcu : WashControllerMcu;
        doc /* Water circulates without heat. */
        assign mcu.heaterOn := false;
        then assign mcu.circPumpOn := true;
        then assign mcu.drainPumpOn := false;
    }

    action def Drain {
        inout mcu : WashControllerMcu;
        doc /* The drain pump runs while there is water. */
        assign mcu.heaterOn := false;
        then assign mcu.circPumpOn := false;
        then assign mcu.drainPumpOn := mcu.waterMassKg > 0.0;
    }

    action def StopAll {
        inout mcu : WashControllerMcu;
        doc /* Heater and pumps off. */
        assign mcu.heaterOn := false;
        then assign mcu.circPumpOn := false;
        then assign mcu.drainPumpOn := false;
    }

    state def WashCycleState {
        doc /* Wash cycle state machine supervised by `WashControllerMcu`. */
        ref part target : WashControllerMcu;
        entry;
        then idle;
        state idle {
            doc /* Waiting for user cycle start with door latched. */
            entry action stopAll : StopAll {
                inout mcu = target;
            }
        }
        state fill {
            doc /* Filling sump through inlet solenoid valve. */
            entry action stopAll : StopAll {
                inout mcu = target;
            }
        }
        state washHeat {
            doc /* Circulating wash water while energizing 1800 W heater to reach >= 333.15 K. */
            do action washAndHeat : WashAndHeat {
                inout mcu = target;
            }
        }
        state rinse {
            doc /* Fresh-water rinse circulation stage. */
            do action circulate : Circulate {
                inout mcu = target;
            }
        }
        state dry {
            doc /* Residual-heat / condensation drying stage. */
            entry action stopAll : StopAll {
                inout mcu = target;
            }
        }
        state drain {
            doc /* Final sump drain back to Idle. */
            do action drain : Drain {
                inout mcu = target;
            }
        }
        state doorOpenPause {
            doc /* Safety-interlocked pause when door is opened mid-cycle; heater and pumps disabled. */
            entry action stopAll : StopAll {
                inout mcu = target;
            }
        }
        state floodFault {
            doc /* Sump pan flood float triggered: close inlet valve, isolate heater, engage emergency drain. */
            do action drain : Drain {
                inout mcu = target;
            }
        }
        transition first idle accept payload : CycleStartTrigger if payload.startPressedFlag >= 1.0 then fill;
        transition first fill accept payload : WaterLevelTrigger if payload.floodDetectedFlag >= target.floodTripFactor then floodFault;
        transition first fill accept payload : WaterLevelTrigger if payload.fillCompleteFlag >= 1.0 then washHeat;
        transition first fill accept payload : DoorLatchTrigger if payload.doorClosedFlag < target.doorClosedFactor then doorOpenPause;
        transition first washHeat accept payload : DoorLatchTrigger if payload.doorClosedFlag < target.doorClosedFactor then doorOpenPause;
        transition first washHeat accept payload : WaterLevelTrigger if payload.floodDetectedFlag >= target.floodTripFactor then floodFault;
        transition first washHeat accept after target.washTime if target.waterTempK >= target.targetWashTempK then rinse;
        transition first rinse accept payload : DoorLatchTrigger if payload.doorClosedFlag < target.doorClosedFactor then doorOpenPause;
        transition first rinse accept payload : StageProgressTrigger if payload.floodDetectedFlag >= target.floodTripFactor then floodFault;
        transition first rinse accept after target.stageTime then dry;
        transition first dry accept payload : DoorLatchTrigger if payload.doorClosedFlag < target.doorClosedFactor then doorOpenPause;
        transition first dry accept after target.stageTime then drain;
        transition first drain accept payload : StageProgressTrigger if payload.floodDetectedFlag >= target.floodTripFactor then floodFault;
        transition first drain accept payload : StageProgressTrigger if payload.stageCompleteFlag >= 1.0 then idle;
        transition first doorOpenPause accept payload : DoorLatchTrigger if payload.doorClosedFlag >= target.doorClosedFactor then washHeat;
        transition first doorOpenPause accept payload : WaterLevelTrigger if payload.floodDetectedFlag >= target.floodTripFactor then floodFault;
        transition first floodFault accept payload : StageProgressTrigger if (payload.floodDetectedFlag < target.floodTripFactor) and (payload.stageCompleteFlag >= 1.0) then drain;
    }

    part def ElectronicsLogicSubsystem {
        doc /* Electronics & logic domain: MCU, temperature sensor, turbidity/level sensor, door interlock. */
        part mcu : WashControllerMcu;
        part tempSensor : WaterTempSensor;
        part turbiditySensor : TurbidityLevelSensor;
        part doorInterlock : DoorLatchInterlock;
        port dcPowerIn : ~ElectricalPowerPort;
        port actuatorCmdOut : CommandPort;
        port hmiCmdIn : ~CommandPort;
        port hmiStatusOut : TelemetryPort;
        port thermalSenseIn : ~ThermalPort;
        port fluidSenseIn : ~FluidPort;
        port doorActuationIn : ~HmiInputPort;
        perform action executeLogic : ExecuteWashCycleLogic;
        interface tempToMcu : TelemetryChannel connect tempSensor.readingOut to mcu.sensorIn;
        interface turbidityToMcu : TelemetryChannel connect turbiditySensor.readingOut to mcu.levelTelemetryIn;
        interface doorInterlockToMcu : TelemetryChannel connect doorInterlock.interlockStatus to mcu.interlockTelemetryIn;
        exhibit state washCycleStateMachine : WashCycleState;
    }

    part def DishwasherControlPanel :> HmiPanel {
        doc /* Front-panel buttons, remaining-time LED/LCD display, and end-of-cycle chime. */
        attribute :>> chimeLevelDb default 58.0;
        attribute nominalCycleDuration : Real default 5400.0 [s] {
            doc /* Wash-program duration, not a processing-path latency. */
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
        port :>> powerIn;
        port :>> userIn;
        port :>> userOut;
        port :>> cmdToLogic;
        port :>> statusFromLogic;
        port :>> chimeOut;
    }

    part def HmiSubsystem {
        doc /* Human-Machine Interface subsystem wrapping the dishwasher control panel. */
        part panel : DishwasherControlPanel;
        port hmiPowerIn : ~ElectricalPowerPort;
        port operatorIn : ~HmiInputPort;
        port operatorOut : HmiFeedbackPort;
        port logicCmdOut : CommandPort;
        port logicStatusIn : ~TelemetryPort;
        port chimeNoiseOut : AcousticPort;
        perform action presentHmi : PresentCycleStatusAndChime;
    }

    part def Dishwasher {
        doc /* Complete multi-domain Dishwasher appliance composed of 4 clean domain subsystems. */
        part power : PowerSubsystem;
        part fluidicMech : FluidicMechSubsystem;
        part electronics : ElectronicsLogicSubsystem;
        part hmi : HmiSubsystem;
        interface dcToElectronics : ElectricalLink connect power.dcRailOut to electronics.dcPowerIn;
        interface dcToHmi : ElectricalLink connect power.dcRailOut to hmi.hmiPowerIn;
        interface switchedPowerToPumps : ElectricalLink connect power.switchedPumpPowerOut to fluidicMech.pumpPowerIn;
        interface mcuToPowerSwitch : CommandChannel connect electronics.actuatorCmdOut to power.switchCmdIn;
        interface mcuToFluidicActuators : CommandChannel connect electronics.actuatorCmdOut to fluidicMech.fluidicCmdIn;
        interface hmiToMcuCmd : CommandChannel connect hmi.logicCmdOut to electronics.hmiCmdIn;
        interface mcuToHmiStatus : TelemetryChannel connect electronics.hmiStatusOut to hmi.logicStatusIn;
        interface heaterToTub : ThermalLink connect power.heaterThermalOut to fluidicMech.tubHeatIn;
        interface tubHeatToTempSensor : ThermalLink connect fluidicMech.tubHeatToSensor to electronics.thermalSenseIn;
        interface tubFluidToTurbiditySensor : FluidLink connect fluidicMech.tubFluidToSensor to electronics.fluidSenseIn;
    }

    part def DishwasherContext {
        doc /* Top-level operational context wiring HumanOperator, Dishwasher, and AmbientEnvironment. */
        part operator : HumanOperator;
        part dishwasher : Dishwasher;
        part ambient : AmbientEnvironment;
        interface operatorToPanel : HmiInputChannel connect operator.userInput to dishwasher.hmi.operatorIn;
        interface operatorToDoorLatch : HmiInputChannel connect operator.userInput to dishwasher.electronics.doorActuationIn;
        interface panelToOperator : HmiFeedbackChannel connect dishwasher.hmi.operatorOut to operator.userFeedback;
        interface tubToAmbient : ThermalLink connect dishwasher.fluidicMech.tubHeatToAmbient to ambient.heatSink;
        interface psuToAmbient : ThermalLink connect dishwasher.power.psuWasteHeatOut to ambient.heatSink;
        interface fluidicMechToAmbientNoise : AcousticLink connect dishwasher.fluidicMech.ambientNoiseOut to ambient.noiseSink;
        interface chimeToAmbient : AcousticLink connect dishwasher.hmi.chimeNoiseOut to ambient.noiseSink;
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

library package SysmlStdUnits {
    doc /* The unit of an attribute that has no value yet: a value is written `= 2.0 [kg]`, an attribute still to be designed carries `@SysmlStdUnits::Unit { symbol = "kg"; }`. */
    private import ScalarValues::*;

    metadata def Unit {
        doc /* symbol: the unit as rsysdsl writes it in a `[unit]` suffix (kg, m/s, J/(kg*K)). */
        attribute symbol : String;
    }
}

// A crate checks this model with the line sysml_checks!
