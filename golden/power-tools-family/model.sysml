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

package PowerToolsFamilyModel {
    private import ScalarValues::*;
    private import SI::*;
    private import SysmlStdFlows::*;
    private import SysmlStdComms::*;
    private import SysmlStdPower::*;
    private import SysmlStdMechanics::*;
    private import SysmlStdElectronics::*;
    private import SysmlStdHmi::*;

    abstract part def Battery18VBase :> BatteryPack {
        doc /* Abstract 18V lithium-ion battery platform sharing voltage rail, BMS bus, and thermal/power ports. */
        attribute :>> nominalVoltage default 18.0 [V];
        attribute :>> maxCurrent default 45.0 [A];
        attribute :>> maxCellTemp default 323.15 [K];
        port :>> chargeIn;
        port :>> bmsBus;
        port :>> powerOut;
        port :>> heatOut;
        port :>> bmsTelemetry;
    }

    part def Battery18V2Ah :> Battery18VBase {
        doc /* Compact 18V 2.0 Ah pack (36 Wh = 129,600 J) optimized for low mass. */
        attribute :>> energyCapacity default 129600.0 [J];
        attribute :>> mass default 0.40 [kg];
        port :>> chargeIn;
        port :>> heatOut;
        port :>> bmsBus;
    }

    part def Battery18V5Ah :> Battery18VBase {
        doc /* High-capacity 18V 5.0 Ah pack (90 Wh = 324,000 J) for sustained high-power tools. */
        attribute :>> energyCapacity default 324000.0 [J];
        attribute :>> mass default 0.68 [kg];
        attribute :>> maxCurrent default 70.0 [A];
        port :>> powerOut;
        port :>> bmsTelemetry;
        port :>> bmsBus;
    }

    variation part def BatteryPackVariant :> Battery18VBase {
        doc /* Interchangeable 18V slide-on battery pack product-line variation. */
        variant part compact2Ah : Battery18V2Ah;
        variant part pro5Ah : Battery18V5Ah;
    }

    part def ToolControllerMcu :> Microcontroller {
        doc /* Embedded tool MCU running variable-speed PWM control and BMS thermal/overcurrent cutoff. */
        attribute :>> supplyVoltage default 3.3 [V];
        attribute pwmCarrierFreq : Real default 20000.0 [Hz];
        attribute cutoffTemp : Real default 343.15 [K];
        attribute overcurrentLimit : Real default 65.0 [A];
        attribute motorEnabled : Boolean default false {
            doc /* Command to the inverter: PWM runs only in `Running`. */
        }
        port :>> powerIn;
        port :>> sensorIn;
        port :>> cmdOut;
        port :>> bus;
        port triggerCmdIn : ~CommandPort;
        port bmsStatusIn : ~TelemetryPort;
        port hmiStatusOut : TelemetryPort;
        port guardSensorIn : ~TelemetryPort;
    }

    part def TriggerHmi :> HmiPanel {
        doc /* Ergonomic tool trigger HMI: variable-speed trigger switch, direction selector, and LED worklight. */
        attribute :>> mass default 0.08 [kg];
        attribute worklightPower : Real default 1.5 [W] {
            @SysmlStdBudget::BudgetRole { role = "power"; }
        }
        attribute forwardDirection : Boolean default true;
        port :>> powerIn;
        port :>> userIn;
        port :>> userOut;
        port :>> cmdToLogic;
        port :>> statusFromLogic;
    }

    part def MotorInverterStage :> ThreePhaseInverter {
        doc /* 3-phase MOSFET inverter stage specializing `sysml-std::ThreePhaseInverter`. */
        attribute :>> outputVoltage default 18.0 [V];
        attribute :>> efficiency default 0.96;
        attribute :>> ratedPower default 1200.0 [W];
        attribute :>> overcurrentLimit default 70.0 [A];
        port :>> powerIn;
        port :>> powerOut;
        port :>> cmdIn;
    }

    part def PlanetaryGearbox :> MechanicalTransmission {
        doc /* Compact planetary reduction gearbox coupling the brushless motor to the tool spindle. */
        attribute :>> mass default 0.35 [kg];
        attribute :>> gearRatio default 12.0;
        attribute :>> efficiency default 0.92;
        attribute :>> noiseLevelDb default 74.0;
        port :>> mechIn;
    }

    part def SpindleMotor :> BrushlessDcMotor {
        doc /* High-power brushless DC spindle motor shared across the 18V tool family. */
        attribute :>> mass default 0.42 [kg];
        attribute :>> ratedPower default 600.0 [W];
        attribute :>> efficiency default 0.89;
        attribute :>> noiseLevelDb default 72.0;
        port :>> powerIn;
        port :>> cmdIn;
        port :>> mechOut;
        port :>> heatOut;
    }

    part def MotorTempSensor :> TemperatureSensor {
        doc /* Tool-mounted NTC thermistor monitoring spindle motor winding temperature. */
        attribute :>> maxMeasurableTemp default 423.15 [K];
        port :>> powerIn;
        port :>> readingOut;
        port :>> thermalSense;
    }

    part def DrillChuckGearbox :> PlanetaryGearbox {
        doc /* Keyless 13 mm chuck gearbox variant for rotary drilling and fastening. */
        attribute :>> gearRatio default 18.0;
        attribute :>> efficiency default 0.92;
        attribute :>> noiseLevelDb default 78.0;
        attribute chuckCapacity : Real default 0.013 [m];
        port :>> mechIn;
    }

    part def ImpactAnvilMechanism :> MechanicalTransmission {
        doc /* Rotary anvil hammer mechanism generating high-torque tangential impacts. */
        attribute :>> mass default 0.42 [kg];
        attribute :>> gearRatio default 9.0;
        attribute :>> efficiency default 0.86;
        attribute :>> noiseLevelDb default 92.0;
        attribute impactRate : Real default 55.0 [Hz];
        port :>> mechIn;
    }

    part def CircularBladeArbor :> MechanicalTransmission {
        doc /* Circular saw blade arbor and blade-guard mechanical safety interlock. */
        attribute :>> mass default 0.48 [kg];
        attribute :>> gearRatio default 3.2;
        attribute :>> efficiency default 0.94;
        attribute :>> noiseLevelDb default 90.0;
        attribute bladeDiameter : Real default 0.165 [m];
        port :>> mechIn;
    }

    part def BladeGuardInterlock :> SafetyInterlockSwitch {
        doc /* Blade-guard mechanical interlock switch gating circular saw spin-up. */
        attribute :>> mass default 0.04 [kg];
        attribute :>> cutoffLatency default 0.012 [s];
        port :>> interlockStatus;
    }

    part def RapidBatteryCharger18V :> BatteryCharger {
        doc /* Mains-powered 18V rapid battery charger specializing `sysml-std::BatteryCharger`. */
        attribute :>> outputVoltage default 21.0 [V];
        attribute :>> ratedPower default 160.0 [W];
        attribute :>> efficiency default 0.91;
        attribute :>> maxChargeCurrent default 8.0 [A];
        port :>> powerIn;
        port :>> powerOut;
        port :>> heatOut;
        port :>> bmsBus;
    }

    part def WorkshopAcMains :> AcMainsSupply {
        doc /* Workshop AC wall mains outlet feeding the battery charger. */
        attribute :>> nominalVoltage default 230.0 [V];
        port :>> powerOut;
    }

    part def WorkshopAmbient :> AmbientEnvironment {
        doc /* Workshop ambient thermal and acoustic sink for physical boundary closure. */
        attribute :>> ambientTemperature default 295.15 [K];
        port :>> heatSink;
        port :>> noiseSink;
    }

    part def WorkshopOperator :> HumanOperator {
        doc /* Workshop operator interacting with tool triggers and status LEDs. */
        attribute :>> mass default 75.0 [kg];
        port :>> userInput;
        port :>> userFeedback;
    }

    action def RegulateMotorPwm;

    action def MonitorThermalAndCurrent;

    action def DeliverSpindleTorque;

    item def ToolSafetyTelemetry {
        doc /* Trigger/sensor telemetry snapshot evaluated by the tool safety state machine. */
        attribute triggerDemand : Real default 0.0;
        attribute motorTemp : Real default 298.15 [K];
        attribute phaseCurrent : Real default 0.0 [A];
    }

    action def StartMotor {
        inout mcu : ToolControllerMcu;
        doc /* The inverter drives the motor. */
        assign mcu.motorEnabled := true;
    }

    action def StopMotor {
        inout mcu : ToolControllerMcu;
        doc /* The inverter is off, whatever the trigger says. */
        assign mcu.motorEnabled := false;
    }

    state def ToolOperatingState {
        doc /* Guarded operating & safety-cutoff state machine for the 18V cordless tool controller. */
        ref part target : ToolControllerMcu;
        entry;
        then idle;
        state idle;
        state running {
            entry action startMotor : StartMotor {
                inout mcu = target;
            }
            exit action stopMotor : StopMotor {
                inout mcu = target;
            }
        }
        state thermalCutoff;
        state overcurrentFault;
        transition first idle accept payload : ToolSafetyTelemetry if payload.triggerDemand > 0.05 and payload.motorTemp <= target.cutoffTemp and payload.phaseCurrent <= target.overcurrentLimit then running;
        transition first running accept payload : ToolSafetyTelemetry if payload.motorTemp > target.cutoffTemp then thermalCutoff;
        transition first running accept payload : ToolSafetyTelemetry if payload.phaseCurrent > target.overcurrentLimit then overcurrentFault;
        transition first running accept payload : ToolSafetyTelemetry if payload.triggerDemand <= 0.05 and payload.motorTemp <= target.cutoffTemp and payload.phaseCurrent <= target.overcurrentLimit then idle;
        transition first thermalCutoff accept payload : ToolSafetyTelemetry if payload.triggerDemand <= 0.05 and payload.motorTemp <= target.cutoffTemp - 10.0 then idle;
        transition first overcurrentFault accept payload : ToolSafetyTelemetry if payload.triggerDemand <= 0.05 and payload.phaseCurrent <= 1.0 then idle;
    }

    requirement def <'TOOL-001'> BatteryRuntimeRequirement {
        doc /* Shared 18V tool platform must sustain at least 300 s of continuous runtime under nominal load. */
        attribute minRuntimeS : Real default 300.0 [s];
        attribute actualRuntimeS : Real {
            doc /* [evidence] Achieved runtime: bound to the configuration's `runtime` (C3 / D6), measured by sim. */
            @SysmlStdUnits::Unit { symbol = "s"; }
        }
        require constraint { actualRuntimeS >= minRuntimeS }
    }

    requirement def <'TOOL-002'> MotorThermalSafetyRequirement {
        doc /* Motor temperature rise under sustained rated load must stay within thermal safety limit (<= 45 K rise). */
        attribute maxTempRiseK : Real default 45.0 [K];
        attribute motorTempRiseK : Real default 34.8 [K];
        require constraint { motorTempRiseK <= maxTempRiseK }
    }

    requirement def <'TOOL-003'> AcousticEmissionLimitRequirement {
        doc /* Tool acoustic emission at the operator ear must remain within occupational limit (<= 95 dBA). */
        attribute maxNoiseDb : Real default 95.0;
        attribute measuredNoiseDb : Real {
            doc /* [evidence] Emitted noise: bound to the tool's declared `maxNoiseDb` (C3 / D6), measured by sim. */
        }
        require constraint { measuredNoiseDb <= maxNoiseDb }
    }

    abstract part def CordlessToolBase {
        doc /* Abstract cordless 18V power tool platform composing shared battery, inverter, motor, MCU, trigger, and thermal sensor. */
        attribute ratedPower : Real default 500.0 [W] {
            doc /*
                Tool rated power: the power budget role, inherited by every `:>> ratedPower`. It is
                the whole tool's rating, so it replaces (does not add to) its parts' power ratings.
            */
            @SysmlStdBudget::BudgetRole { role = "power"; aggregate = true; }
        }
        attribute maxNoiseDb : Real default 85.0;
        attribute mass : Real default 1.80 [kg] {
            doc /*
                Complete tool mass: the mass budget role, inherited by every `:>> mass`. It is the
                whole tool's mass, so it replaces (does not add to) its parts' masses.
            */
            @SysmlStdBudget::BudgetRole { role = "mass"; aggregate = true; }
        }
        ref part battery : Battery18VBase {
            doc /*
                The slide-on pack the tool runs from: a reference, owned by whoever holds the pack
                (a `ToolConfiguration`, the workshop), so the tool's aggregate mass excludes it.
            */
        }
        part inverter : MotorInverterStage;
        part motor : SpindleMotor;
        part mcu : ToolControllerMcu;
        part trigger : TriggerHmi;
        part tempSensor : MotorTempSensor;
        port userIn : ~HmiInputPort;
        port userOut : HmiFeedbackPort;
        port heatOut : ThermalPort;
        port noiseOut : AcousticPort;
        perform action pwm : RegulateMotorPwm;
        perform action monitor : MonitorThermalAndCurrent;
        perform action torque : DeliverSpindleTorque;
        interface batteryToInverter : ElectricalLink connect battery.powerOut to inverter.powerIn;
        interface batteryToMcu : ElectricalLink connect battery.powerOut to mcu.powerIn;
        interface batteryToTrigger : ElectricalLink connect battery.powerOut to trigger.powerIn;
        interface batteryToTempSensor : ElectricalLink connect battery.powerOut to tempSensor.powerIn;
        interface inverterToMotor : ElectricalLink connect inverter.powerOut to motor.powerIn;
        interface triggerToMcuCmd : CommandChannel connect trigger.cmdToLogic to mcu.triggerCmdIn;
        interface mcuToTriggerStatus : TelemetryChannel connect mcu.hmiStatusOut to trigger.statusFromLogic;
        interface mcuToInverterCmd : CommandChannel connect mcu.cmdOut to inverter.cmdIn;
        interface mcuToMotorCmd : CommandChannel connect mcu.cmdOut to motor.cmdIn;
        interface bmsToMcuTelemetry : TelemetryChannel connect battery.bmsTelemetry to mcu.bmsStatusIn;
        interface tempSensorToMcu : TelemetryChannel connect tempSensor.readingOut to mcu.sensorIn;
        interface batteryToMcuBmsBus : I2cChannel connect battery.bmsBus to mcu.bus;
        interface motorToTempSensor : ThermalLink connect motor.heatOut to tempSensor.thermalSense;
        satisfy requirement : MotorThermalSafetyRequirement;
        satisfy requirement : AcousticEmissionLimitRequirement {
            attribute :>> measuredNoiseDb = CordlessToolBase::maxNoiseDb;
        }
    }

    part def CordlessDrill :> CordlessToolBase {
        doc /* 18V brushless cordless drill-driver specializing `CordlessToolBase` with a 2-speed planetary chuck gearbox. */
        attribute :>> ratedPower default 550.0 [W];
        attribute :>> maxNoiseDb default 79.0;
        attribute :>> mass default 1.95 [kg];
        attribute maxTorqueNm : Real default 65.0 [N*m];
        part chuckGearbox : DrillChuckGearbox;
        ref part base : CordlessToolBase {
            doc /*
                The inherited platform, reached as `base.motor` by `connect`: a reference, not a
                second owned platform (the tool *is* a `CordlessToolBase`, so budgets count it once).
            */
        }
        port :>> userIn;
        port :>> userOut;
        port :>> heatOut;
        port :>> noiseOut;
        interface motorToChuck : MechanicalLink connect motor.mechOut to chuckGearbox.mechIn;
    }

    part def ImpactDriver :> CordlessToolBase {
        doc /* 18V cordless impact driver specializing `CordlessToolBase` with a tangential anvil hammer mechanism. */
        attribute :>> ratedPower default 650.0 [W];
        attribute :>> maxNoiseDb default 92.0;
        attribute :>> mass default 1.75 [kg];
        attribute maxImpactTorqueNm : Real default 180.0 [N*m];
        part anvilMechanism : ImpactAnvilMechanism;
        ref part base : CordlessToolBase {
            doc /*
                The inherited platform, reached as `base.motor` by `connect`: a reference, not a
                second owned platform (the tool *is* a `CordlessToolBase`, so budgets count it once).
            */
        }
        port :>> userIn;
        port :>> userOut;
        port :>> heatOut;
        port :>> noiseOut;
        interface motorToAnvil : MechanicalLink connect motor.mechOut to anvilMechanism.mechIn;
    }

    part def CircularSaw :> CordlessToolBase {
        doc /* 18V cordless circular saw specializing `CordlessToolBase` with a 165 mm blade arbor and mechanical guard interlock. */
        attribute :>> ratedPower default 1100.0 [W];
        attribute :>> maxNoiseDb default 90.0;
        attribute :>> mass default 3.10 [kg];
        attribute maxCutDepth : Real default 0.057 [m];
        part bladeArbor : CircularBladeArbor;
        part guardInterlock : BladeGuardInterlock;
        ref part base : CordlessToolBase {
            doc /*
                The inherited platform, reached as `base.motor` by `connect`: a reference, not a
                second owned platform (the tool *is* a `CordlessToolBase`, so budgets count it once).
            */
        }
        port :>> userIn;
        port :>> userOut;
        port :>> heatOut;
        port :>> noiseOut;
        interface motorToArbor : MechanicalLink connect motor.mechOut to bladeArbor.mechIn;
        interface guardInterlockToMcu : TelemetryChannel connect guardInterlock.interlockStatus to mcu.guardSensorIn;
    }

    variation part def PowerToolVariant :> CordlessToolBase {
        doc /* Product-line variation over the shared-platform 18V cordless tool family. */
        variant part drill : CordlessDrill;
        variant part impact : ImpactDriver;
        variant part saw : CircularSaw;
    }

    part def ToolConfiguration {
        doc /*
            One configuration of the product line: a tool of the family on a slide-on battery pack.
            Both are product-line choices (variation usages); the configuration's runtime is the
            pack's energy over the tool's rated power, and TOOL-001 is bound to it.
        */
        attribute runtime : Real = (battery.energyCapacity / tool.ratedPower) [s] {
            doc /* Continuous runtime at rated power (derived, not a budget contributor). */
            @SysmlStdBudget::BudgetRole { role = "none"; }
        }
        part tool : PowerToolVariant;
        part battery : BatteryPackVariant;
        interface packToTool : ElectricalLink connect battery.powerOut to tool.inverter.powerIn;
        satisfy requirement : BatteryRuntimeRequirement {
            attribute :>> actualRuntimeS = ToolConfiguration::runtime;
        }
    }

    part def PowerToolWorkshop {
        doc /* Top-level workshop context wiring the operator, all three 18V tools, rapid charger, AC mains, and ambient sink. */
        part operator : WorkshopOperator;
        part drill : CordlessDrill;
        part impactDriver : ImpactDriver;
        part circularSaw : CircularSaw;
        part charger : RapidBatteryCharger18V;
        part spareBattery : Battery18V2Ah;
        part toolPacks[3] : Battery18V5Ah {
            doc /* The 5 Ah packs the three tools run from (a tool only references its pack). */
        }
        part acMains : WorkshopAcMains;
        part ambient : WorkshopAmbient;
        interface operatorToDrill : HmiInputChannel connect operator.userInput to drill.userIn;
        interface drillToOperator : HmiFeedbackChannel connect drill.userOut to operator.userFeedback;
        interface operatorToImpact : HmiInputChannel connect operator.userInput to impactDriver.userIn;
        interface impactToOperator : HmiFeedbackChannel connect impactDriver.userOut to operator.userFeedback;
        interface operatorToSaw : HmiInputChannel connect operator.userInput to circularSaw.userIn;
        interface sawToOperator : HmiFeedbackChannel connect circularSaw.userOut to operator.userFeedback;
        interface mainsToCharger : ElectricalLink connect acMains.powerOut to charger.powerIn;
        interface chargerToSpareBattery : ElectricalLink connect charger.powerOut to spareBattery.chargeIn;
        interface chargerToSpareBatteryBms : I2cChannel connect charger.bmsBus to spareBattery.bmsBus;
        interface drillHeatToAmbient : ThermalLink connect drill.heatOut to ambient.heatSink;
        interface impactHeatToAmbient : ThermalLink connect impactDriver.heatOut to ambient.heatSink;
        interface sawHeatToAmbient : ThermalLink connect circularSaw.heatOut to ambient.heatSink;
        interface chargerHeatToAmbient : ThermalLink connect charger.heatOut to ambient.heatSink;
        interface spareBatteryHeatToAmbient : ThermalLink connect spareBattery.heatOut to ambient.heatSink;
        interface drillNoiseToAmbient : AcousticLink connect drill.noiseOut to ambient.noiseSink;
        interface impactNoiseToAmbient : AcousticLink connect impactDriver.noiseOut to ambient.noiseSink;
        interface sawNoiseToAmbient : AcousticLink connect circularSaw.noiseOut to ambient.noiseSink;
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
